//! The codecs under comparison and how to call them, limited to one thread each.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Codec {
    pub name: &'static str,
    extension: &'static str,
    encoder: Tool,
    decoder: Tool,
}

struct Tool {
    program: &'static str,
    /// `{in}` and `{out}` stand for the input and output file.
    args: &'static str,
    version_args: &'static str,
}

/// Every other codec is compared with the first one.
pub const CODECS: &[Codec] = &[
    flac("flac -8 -e -p", "-8 -e -p -j1 -s -f -o {out} {in}"),
    flac("flac -8", "-8 -j1 -s -f -o {out} {in}"),
    Codec {
        name: "wavpack -hh -x3",
        extension: "wv",
        encoder: Tool {
            program: "wavpack",
            args: "-hh -x3 --threads=1 -q -y {in} -o {out}",
            version_args: "--version",
        },
        decoder: Tool {
            program: "wvunpack",
            args: "--threads=1 -q -y {in} -o {out}",
            version_args: "--version",
        },
    },
    mac("mac normal", "{in} {out} -c2000 -threads=1"),
    mac("mac extra high", "{in} {out} -c4000 -threads=1"),
    ofr("ofr 2 (default)", "--encode --preset 2 {in} --output {out}"),
    ofr("ofr 10", "--encode --preset 10 {in} --output {out}"),
];

const fn flac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "flac",
        encoder: Tool {
            program: "flac",
            args,
            version_args: "--version",
        },
        decoder: Tool {
            program: "flac",
            args: "-d -s -f -o {out} {in}",
            version_args: "--version",
        },
    }
}

const fn mac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "ape",
        encoder: Tool {
            program: "mac",
            args,
            version_args: "",
        },
        decoder: Tool {
            program: "mac",
            args: "{in} {out} -d -threads=1",
            version_args: "",
        },
    }
}

const fn ofr(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "ofr",
        encoder: Tool {
            program: "ofr",
            args,
            version_args: "",
        },
        decoder: Tool {
            program: "ofr",
            args: "--decode {in} --output {out}",
            version_args: "",
        },
    }
}

impl Codec {
    pub fn encoded_path(&self, dir: &Path, stem: &str) -> PathBuf {
        dir.join(format!("{stem}.{}", self.extension))
    }

    pub fn encode(&self, input: &Path, output: &Path) -> io::Result<()> {
        self.encoder.run(input, output)
    }

    pub fn decode(&self, input: &Path, output: &Path) -> io::Result<()> {
        self.decoder.run(input, output)
    }

    pub fn is_installed(&self) -> bool {
        [&self.encoder, &self.decoder]
            .iter()
            .all(|tool| tool.start(&[]).is_ok())
    }

    /// The first line of output that mentions the version.
    pub fn version(&self) -> String {
        let args: Vec<_> = self.encoder.version_args.split_whitespace().collect();
        let Ok(output) = self.encoder.start(&args) else {
            return "unknown".to_owned();
        };
        let text = [output.stdout, output.stderr].concat();
        String::from_utf8_lossy(&text)
            .lines()
            .find(|line| line.contains(|c: char| c.is_ascii_digit()))
            .and_then(|line| line.split(" Copyright").next())
            .map_or("unknown", |line| line.trim_matches(['-', ' ']))
            .to_owned()
    }
}

impl Tool {
    /// Prefers the copy that the install scripts put inside the project.
    fn command(&self) -> Command {
        let local = crate::project_root()
            .join("tools/codecs/bin")
            .join(self.program);
        if local.exists() {
            Command::new(local)
        } else {
            Command::new(self.program)
        }
    }

    fn start(&self, args: &[&str]) -> io::Result<std::process::Output> {
        self.command().args(args).stdin(Stdio::null()).output()
    }

    fn run(&self, input: &Path, output: &Path) -> io::Result<()> {
        let mut command = self.command();
        for arg in self.args.split_whitespace() {
            match arg {
                "{in}" => command.arg(input),
                "{out}" => command.arg(output),
                _ => command.arg(arg),
            };
        }
        let result = command.stdin(Stdio::null()).output()?;
        if result.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "{} failed on {}: {}",
            self.program,
            input.display(),
            String::from_utf8_lossy(&result.stderr).trim()
        )))
    }
}
