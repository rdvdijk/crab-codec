//! The command line program `crab`.

use clap::{Args, Parser, Subcommand, ValueEnum};
use crab_codec::{AudioFormat, Settings, ThreadPool};
use std::num::NonZero;
use std::process::ExitCode;
use std::thread;

use files::Location;

mod convert;
mod files;
mod histogram;
mod info;
mod input;
mod progress;
mod tag;
mod terminal;

/// Bytes that are left free for later changes to the tags.
const DEFAULT_PADDING: u32 = 4096;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Lossless audio compression that gives back exactly the same audio, and the same WAV file.
#[derive(Parser)]
#[command(name = "crab", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Convert WAV, FLAC or raw audio to CRAB
    Encode(EncodeArgs),
    /// Convert CRAB files to WAV or raw audio
    ///
    /// A WAV file comes back exactly as it was, so without changes that were made to the tags in
    /// the CRAB file. Other WAV files get no tags or pictures.
    Decode(DecodeArgs),
    /// Check whether CRAB files are intact
    Test(TestArgs),
    /// Show what CRAB files contain
    Info(InfoArgs),
    /// Show, change or export tags and pictures
    Tag(tag::TagArgs),
}

impl Command {
    fn is_quiet(&self) -> bool {
        match self {
            Self::Encode(args) => args.inputs.quiet,
            Self::Decode(args) => args.inputs.quiet,
            Self::Test(args) => args.inputs.quiet,
            Self::Info(args) => args.inputs.quiet,
            Self::Tag(_) => false,
        }
    }
}

#[derive(Args)]
struct Inputs {
    /// Files to read, or - for standard input
    #[arg(required = true, value_name = "FILE")]
    files: Vec<Location>,
    /// Also accept folders, and handle all suitable files in them
    #[arg(short, long)]
    recursive: bool,
    /// Number of threads. The default is one for each processor
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..=1024))]
    threads: Option<u16>,
    /// Only report problems
    #[arg(short, long)]
    quiet: bool,
}

impl Inputs {
    fn thread_count(&self) -> usize {
        self.threads.map_or_else(
            || thread::available_parallelism().map_or(1, NonZero::get),
            usize::from,
        )
    }

    /// `None` if the calling thread should do all the work.
    fn pool(&self) -> Result<Option<ThreadPool>> {
        let threads = NonZero::new(self.thread_count()).filter(|count| count.get() > 1);
        let pool = threads.map(ThreadPool::new).transpose();
        pool.map_err(|error| format!("cannot start the threads: {error}").into())
    }
}

#[derive(Args)]
struct Output {
    /// File or folder to write, or - for standard output. The default is next to the input
    #[arg(short, long, value_name = "PATH")]
    output: Option<Location>,
    /// Replace files that already exist
    #[arg(short, long)]
    force: bool,
}

#[derive(Args)]
struct EncodeArgs {
    #[command(flatten)]
    inputs: Inputs,
    #[command(flatten)]
    output: Output,
    #[arg(short, long, value_enum, default_value_t = Preset::Normal)]
    preset: Preset,
    /// Do not store what is needed to restore the WAV file byte for byte, only the audio and tags
    #[arg(long)]
    discard_wav_data: bool,
    /// Do not decode the result to check it. Output to a pipe is never checked
    #[arg(long)]
    no_verify: bool,
    /// Read raw audio: interleaved signed little-endian integers of whole bytes. In folders, this
    /// handles files with the extension raw
    #[arg(long, value_name = "RATE,CHANNELS,BITS", value_parser = parse_raw_format)]
    raw_format: Option<AudioFormat>,
    /// Room for later changes to the tags, in bytes
    #[arg(long, value_name = "BYTES", default_value_t = DEFAULT_PADDING)]
    padding: u32,
}

#[derive(Clone, Copy, ValueEnum)]
enum Preset {
    /// Much quicker, especially to decode, with larger files that are still smaller than FLAC
    Fast,
    Normal,
    /// The smallest files, but slower to encode and decode
    Max,
}

impl Preset {
    fn settings(self) -> Settings {
        match self {
            Self::Fast => Settings::fast(),
            Self::Normal => Settings::normal(),
            Self::Max => Settings::max(),
        }
    }

    /// The part of the time that encoding takes if the result is checked.
    fn encoding_part(self) -> f64 {
        match self {
            // Here, reading and checking the FLAC file takes most of the time.
            Self::Fast => 0.8,
            Self::Normal | Self::Max => 0.55,
        }
    }
}

#[derive(Args)]
struct DecodeArgs {
    #[command(flatten)]
    inputs: Inputs,
    #[command(flatten)]
    output: Output,
    /// Write raw audio: interleaved signed little-endian integers of whole bytes
    #[arg(long)]
    raw: bool,
    /// Decode damaged files too, with silence in place of the missing audio
    #[arg(long, conflicts_with = "raw")]
    salvage: bool,
    /// Also salvage files that would become more than 1 GB and 100 times as large
    #[arg(long, requires = "salvage")]
    allow_huge: bool,
}

#[derive(Args)]
struct TestArgs {
    #[command(flatten)]
    inputs: Inputs,
}

#[derive(Args)]
struct InfoArgs {
    #[command(flatten)]
    inputs: Inputs,
    /// Decode the audio and show its MD5 hash, which FLAC files contain as well
    #[arg(long)]
    md5: bool,
    /// Show how the bitrate varies, and how the audio is compressed
    #[arg(long)]
    histogram: bool,
}

fn parse_raw_format(text: &str) -> std::result::Result<AudioFormat, String> {
    let fields: Vec<_> = text.split(',').collect();
    let &[rate, channels, bits] = &fields[..] else {
        return Err("expected three numbers, such as 44100,2,16".into());
    };
    let number = |field: &str, max: u32| {
        let number = field.trim().parse::<u32>().ok();
        number
            .filter(|&number| number <= max)
            .ok_or(format!("{field} is not a valid number"))
    };
    Ok(AudioFormat::new(
        number(rate, u32::MAX)?,
        number(channels, 255)? as u8,
        number(bits, 255)? as u8,
    ))
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    files::remove_temporary_files_when_interrupted();
    if !command.is_quiet() {
        // Standard output is only for results, which can go to another program.
        terminal::show(concat!("CRAB ", env!("CARGO_PKG_VERSION"), "\n"));
    }
    let result = match command {
        Command::Encode(args) => convert::encode(&args),
        Command::Decode(args) => convert::decode(&args),
        Command::Test(args) => convert::test(&args),
        Command::Info(args) => info::info(&args),
        Command::Tag(args) => tag::tag(&args),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            terminal::show_line(&format!("crab: {error}"));
            ExitCode::FAILURE
        }
    }
}
