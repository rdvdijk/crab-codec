//! The codecs under comparison and how to call them, limited to one thread each.

use crate::{Result, crab};
use crab_codec::Settings;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Codec {
    pub name: &'static str,
    extension: &'static str,
    implementation: Implementation,
}

enum Implementation {
    Crab(fn() -> Settings),
    Installed { encoder: Tool, decoder: Tool },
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
        implementation: Implementation::Installed {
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
    },
    mac("mac normal", "{in} {out} -c2000 -threads=1"),
    mac("mac extra high", "{in} {out} -c4000 -threads=1"),
    ofr("ofr 2 (default)", "--encode --preset 2 {in} --output {out}"),
    ofr("ofr 10", "--encode --preset 10 {in} --output {out}"),
    crab("crab fast", Settings::fast),
    crab("crab normal", Settings::normal),
    crab("crab max", Settings::max),
];

const fn crab(name: &'static str, settings: fn() -> Settings) -> Codec {
    Codec {
        name,
        extension: "crab",
        implementation: Implementation::Crab(settings),
    }
}

const fn flac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "flac",
        implementation: Implementation::Installed {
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
        },
    }
}

const fn mac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "ape",
        implementation: Implementation::Installed {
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
        },
    }
}

const fn ofr(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        extension: "ofr",
        implementation: Implementation::Installed {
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
        },
    }
}

impl Codec {
    pub fn encoded_path(&self, dir: &Path, stem: &str) -> PathBuf {
        dir.join(format!("{stem}.{}", self.extension))
    }

    pub fn encode(&self, input: &Path, output: &Path) -> Result<()> {
        match &self.implementation {
            Implementation::Crab(settings) => crab::encode(input, output, &settings()),
            Implementation::Installed { encoder, .. } => Ok(encoder.run(input, output)?),
        }
    }

    pub fn decode(&self, input: &Path, output: &Path) -> Result<()> {
        match &self.implementation {
            Implementation::Crab(_) => crab::decode(input, output),
            Implementation::Installed { decoder, .. } => Ok(decoder.run(input, output)?),
        }
    }

    pub fn is_installed(&self) -> bool {
        match &self.implementation {
            Implementation::Crab(_) => true,
            Implementation::Installed { encoder, decoder } => [encoder, decoder]
                .iter()
                .all(|tool| tool.start(&[]).is_ok()),
        }
    }

    pub fn version(&self) -> String {
        match &self.implementation {
            Implementation::Crab(_) => "crab-codec from this repository".to_owned(),
            Implementation::Installed { encoder, .. } => encoder.version(),
        }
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

    /// The first line of output that mentions the version.
    fn version(&self) -> String {
        let args: Vec<_> = self.version_args.split_whitespace().collect();
        let Ok(output) = self.start(&args) else {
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
