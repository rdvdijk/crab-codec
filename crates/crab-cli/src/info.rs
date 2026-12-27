//! The command `info`.

use crate::convert::{CRAB, open};
use crate::files::{self, InputFile, Job};
use crate::input::to_raw;
use crate::progress::{clock, size};
use crate::{InfoArgs, Result};
use crab_codec::{MetadataBlock, Picture, Tags, ThreadPool};
use std::fmt::Write as _;
use std::io::{self, Write as _};

pub fn info(args: &InfoArgs) -> Result<bool> {
    let plan = files::find_inputs(&args.inputs, CRAB);
    let pool = args.inputs.pool().filter(|_| args.md5);
    let mut went_well = plan.problems.is_empty() && !plan.jobs.is_empty();
    for problem in &plan.problems {
        eprintln!("crab: {problem}");
    }
    // One at a time, so that the order stays the same.
    for job in &plan.jobs {
        match describe(job, args.md5, pool.clone()) {
            Ok(text) => print(text.as_bytes())?,
            Err(error) => {
                eprintln!("crab: {}: {error}", job.input.display());
                went_well = false;
            }
        }
    }
    Ok(went_well)
}

/// Writes to standard output, unless the program that reads it has stopped.
pub fn print(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

fn describe(job: &Job, with_md5: bool, pool: Option<ThreadPool>) -> Result<String> {
    let input = InputFile::open(&job.input)?;
    let mut decoder = open(&input.file, pool)?;
    let format = decoder.format();
    let samples = decoder.total_samples()?;
    let hash = decoder.audio_hash()?;
    let file_bytes = input.file.metadata()?.len();
    let audio_bytes = samples * u64::from(format.channels) * u64::from(format.bits.div_ceil(8));

    let mut out = String::new();
    let mut line = |name: &str, value: String| {
        writeln!(out, "  {name:<14}{value}").expect("writing to a string cannot fail");
    };
    let channels = match format.channels {
        1 => "1 channel".into(),
        count => format!("{count} channels"),
    };
    let speakers = match format.channel_mask {
        0 => String::new(),
        mask => format!(" (speakers {mask:#x})"),
    };
    let (rate, bits) = (format.sample_rate, format.bits);
    line(
        "Audio",
        format!("{rate} Hz, {bits} bits, {channels}{speakers}"),
    );
    let seconds = samples / u64::from(rate);
    line("Length", format!("{} ({samples} samples)", clock(seconds)));
    let percentage = 100.0 * file_bytes as f64 / audio_bytes.max(1) as f64;
    let file_size = size(file_bytes);
    line(
        "Size",
        format!("{file_size}, {percentage:.1}% of the audio"),
    );
    match hash {
        Some(hash) => line("BLAKE3", hex(&hash)),
        None => line(
            "BLAKE3",
            "missing, because the end of the file is damaged".into(),
        ),
    }
    if with_md5 {
        let mut md5 = md5::Context::new();
        decoder.seek(0)?;
        while let Some(block) = decoder.read()? {
            md5.consume(to_raw(&block.samples, bits));
        }
        line("MD5", hex(&md5.finalize().0));
    }
    if !decoder.metadata_is_intact() {
        line("Metadata", "damaged, so some of it may be missing".into());
    }
    for block in decoder.metadata() {
        let bytes = size(block.data.len() as u64);
        match block.kind {
            MetadataBlock::ORIGINAL_FILE => {
                line("Original file", "WAV, can be restored byte for byte".into());
            }
            MetadataBlock::CUE_SHEET => line("Cue sheet", bytes),
            MetadataBlock::PADDING => line("Padding", bytes),
            MetadataBlock::PICTURE => line("Picture", describe_picture(&block.data)),
            MetadataBlock::TAGS => match Tags::parse(&block.data) {
                Some(tags) => {
                    for (name, value) in tags.iter() {
                        line("Tag", printable(&format!("{name}={value}")));
                    }
                }
                None => line("Tags", "invalid".into()),
            },
            kind => line("Unknown data", format!("{bytes} of kind {kind}")),
        }
    }
    Ok(format!("{}\n{out}", job.input.display()))
}

fn describe_picture(data: &[u8]) -> String {
    let Some(picture) = Picture::parse(data) else {
        return "invalid".into();
    };
    let kind = match picture.picture_type {
        Picture::FRONT_COVER => "front cover".into(),
        4 => "back cover".into(),
        other => format!("type {other}"),
    };
    let mut text = format!("{kind}, {}", printable(&picture.mime_type));
    if picture.width > 0 && picture.height > 0 {
        text += &format!(", {} x {}", picture.width, picture.height);
    }
    text + ", " + &size(picture.data.len() as u64)
}

/// Text from a file must not be able to control the terminal.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            character if character.is_control() => char::REPLACEMENT_CHARACTER,
            character => character,
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
