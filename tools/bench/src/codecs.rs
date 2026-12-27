//! The codecs under comparison and how to call them.

use crate::{Result, project_root};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct Codec {
    pub name: &'static str,
    /// Settings of the same program share a family.
    pub family: &'static str,
    extension: &'static str,
    encoder: Tool,
    decoder: Tool,
}

pub struct Tool {
    program: &'static str,
    /// `{in}` and `{out}` stand for the input and output file, `{threads}` for the number of
    /// threads, and `{pcm}` for ffmpeg's name of the sample format.
    args: &'static str,
    version_args: &'static str,
    /// 1 if the program cannot use more.
    max_threads: usize,
}

/// What a tool has to do.
#[derive(Clone, Copy)]
pub struct Task<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    /// Bits per sample.
    pub bits: u16,
    pub threads: usize,
}

const MANY: usize = usize::MAX;

/// Every other codec is compared with the first one.
pub const CODECS: &[Codec] = &[
    flac("flac -8 -e -p", "-8 -e -p -j{threads} -s -f -o {out} {in}"),
    flac("flac -8", "-8 -j{threads} -s -f -o {out} {in}"),
    flac("flac -5 (default)", "-5 -j{threads} -s -f -o {out} {in}"),
    Codec {
        name: "alac (ffmpeg)",
        family: "ALAC",
        extension: "m4a",
        encoder: ffmpeg("-v error -y -i {in} -map_metadata -1 -c:a alac {out}"),
        decoder: ffmpeg("-v error -y -threads {threads} -i {in} -bitexact -c:a {pcm} {out}"),
    },
    wavpack(
        "wavpack (default)",
        "--threads={threads} -q -y {in} -o {out}",
    ),
    wavpack(
        "wavpack -hh -x3",
        "-hh -x3 --threads={threads} -q -y {in} -o {out}",
    ),
    mac("mac normal", "{in} {out} -c2000 -threads={threads}"),
    mac("mac extra high", "{in} {out} -c4000 -threads={threads}"),
    ofr("ofr 2 (default)", "--encode --preset 2 {in} --output {out}"),
    ofr("ofr 10", "--encode --preset 10 {in} --output {out}"),
    crab(
        "crab fast",
        "encode -q -f --no-verify --threads {threads} -p fast {in} -o {out}",
    ),
    crab(
        "crab normal",
        "encode -q -f --no-verify --threads {threads} {in} -o {out}",
    ),
    crab(
        "crab max",
        "encode -q -f --no-verify --threads {threads} -p max {in} -o {out}",
    ),
];

const fn tool(program: &'static str, args: &'static str, max_threads: usize) -> Tool {
    Tool {
        program,
        args,
        version_args: "--version",
        max_threads,
    }
}

const fn crab(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        family: "CRAB",
        extension: "crab",
        encoder: tool("crab", args, MANY),
        decoder: tool(
            "crab",
            "decode -q -f --threads {threads} {in} -o {out}",
            MANY,
        ),
    }
}

const fn flac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        family: "FLAC",
        extension: "flac",
        encoder: tool("flac", args, MANY),
        decoder: tool("flac", "-d -s -f -o {out} {in}", 1),
    }
}

const fn ffmpeg(args: &'static str) -> Tool {
    let mut tool = tool("ffmpeg", args, MANY);
    tool.version_args = "-version";
    tool
}

const fn wavpack(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        family: "WavPack",
        extension: "wv",
        encoder: tool("wavpack", args, 12),
        decoder: tool("wvunpack", "--threads={threads} -q -y {in} -o {out}", 12),
    }
}

const fn mac(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        family: "Monkey's Audio",
        extension: "ape",
        encoder: silent(tool("mac", args, 32)),
        decoder: silent(tool("mac", "{in} {out} -d -threads={threads}", 32)),
    }
}

const fn ofr(name: &'static str, args: &'static str) -> Codec {
    Codec {
        name,
        family: "OptimFROG",
        extension: "ofr",
        encoder: silent(tool("ofr", args, 1)),
        decoder: silent(tool("ofr", "--decode {in} --output {out}", 1)),
    }
}

/// For programs that only show their version if they get no arguments.
const fn silent(mut tool: Tool) -> Tool {
    tool.version_args = "";
    tool
}

impl Codec {
    pub fn encoded_path(&self, dir: &Path, stem: &str) -> PathBuf {
        dir.join(format!("{stem}.{}", self.extension))
    }

    pub fn is_crab(&self) -> bool {
        self.family == "CRAB"
    }

    pub fn encode(&self, task: Task) -> Result<()> {
        Ok(self.encoder.run(task)?)
    }

    pub fn decode(&self, task: Task) -> Result<()> {
        Ok(self.decoder.run(task)?)
    }

    pub fn encoder(&self) -> &Tool {
        &self.encoder
    }

    pub fn decoder(&self) -> &Tool {
        &self.decoder
    }

    pub fn is_installed(&self) -> bool {
        [&self.encoder, &self.decoder]
            .iter()
            .all(|tool| tool.start(&[]).is_ok())
    }

    pub fn version(&self) -> String {
        self.encoder.version()
    }
}

impl Tool {
    /// Prefers the copy that the install scripts put inside the project.
    fn command(&self) -> Command {
        let local = if self.program == "crab" {
            project_root().join("target/release/crab")
        } else {
            project_root().join("tools/codecs/bin").join(self.program)
        };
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

    /// As a user would type it.
    pub fn description(&self) -> String {
        format!("{} {}", self.program, self.args)
    }

    fn prepare(&self, task: Task) -> Command {
        let threads = task.threads.min(self.max_threads).to_string();
        let mut command = self.command();
        for arg in self.args.split_whitespace() {
            match arg {
                "{in}" => command.arg(task.input),
                "{out}" => command.arg(task.output),
                "{pcm}" => command.arg(format!("pcm_s{}le", task.bits)),
                _ => command.arg(arg.replace("{threads}", &threads)),
            };
        }
        command.stdin(Stdio::null());
        command
    }

    pub fn spawn(&self, task: Task) -> io::Result<Child> {
        self.prepare(task)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    fn run(&self, task: Task) -> io::Result<()> {
        let result = self.prepare(task).output()?;
        if result.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "{} failed on {}: {}",
            self.program,
            task.input.display(),
            String::from_utf8_lossy(&result.stderr).trim()
        )))
    }
}
