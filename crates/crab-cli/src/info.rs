//! The command `info`.

use crate::convert::{CRAB, audio_bytes, open};
use crate::files::{self, InputFile, Job};
use crate::histogram::histogram;
use crate::input::to_raw;
use crate::progress::{clock, size};
use crate::terminal::{printable, show_line};
use crate::{InfoArgs, Result};
use crab_codec::{MetadataBlock, Picture, Tags, ThreadPool};
use std::fmt::Write as _;
use std::io::{self, Write as _};

/// The speakers in the order of the bits of `AudioFormat::channel_mask`.
const SPEAKERS: [&str; 18] = [
    "front left",
    "front right",
    "front center",
    "low frequencies",
    "back left",
    "back right",
    "front left of center",
    "front right of center",
    "back center",
    "side left",
    "side right",
    "top center",
    "top front left",
    "top front center",
    "top front right",
    "top back left",
    "top back center",
    "top back right",
];
const FRONT_LEFT_AND_RIGHT: u32 = 0x3;
const FRONT_CENTER: u32 = 0x4;

pub fn info(args: &InfoArgs) -> Result<bool> {
    let plan = files::find_inputs(&args.inputs, CRAB);
    let pool = args.inputs.pool()?.filter(|_| args.md5);
    let mut went_well = plan.problems.is_empty() && !plan.jobs.is_empty();
    for problem in &plan.problems {
        show_line(&format!("crab: {problem}"));
    }
    // One at a time, so that the order stays the same.
    for job in &plan.jobs {
        match describe(job, args, pool.clone()) {
            Ok(text) => print(text.as_bytes())?,
            Err(error) => {
                show_line(&format!("crab: {}: {error}", job.input));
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

fn describe(job: &Job, args: &InfoArgs, pool: Option<ThreadPool>) -> Result<String> {
    let input = InputFile::open(&job.input)?;
    let mut decoder = open(&input.file, pool)?;
    let format = decoder.format();
    let samples = decoder.total_samples()?;
    let hash = decoder.audio_hash()?;
    let file_bytes = input.file.metadata()?.len();
    let audio_bytes = audio_bytes(&mut decoder)?;

    let mut out = String::new();
    let mut line = |name: &str, value: String| {
        writeln!(out, "  {name:<14}{value}").expect("writing to a string cannot fail");
    };
    let channels = match format.channels {
        1 => "1 channel".into(),
        count => format!("{count} channels"),
    };
    let speakers = match (format.channels, format.channel_mask) {
        (_, 0) | (1, FRONT_CENTER) | (2, FRONT_LEFT_AND_RIGHT) => String::new(),
        (_, mask) => format!(" ({})", speakers(mask)),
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
    line("Size", format!("{file_size}, {percentage:.1}%"));
    match hash {
        Some(hash) => line("BLAKE3", hex(&hash)),
        None => line(
            "BLAKE3",
            "missing, because the end of the file is damaged".into(),
        ),
    }
    if args.md5 {
        let mut md5 = md5::Context::new();
        decoder.seek(0)?;
        while let Some(block) = decoder.read()? {
            md5.consume(to_raw(&block.samples, format));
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
    if args.histogram {
        out += &histogram(&decoder.frames()?, format, samples);
    }
    Ok(format!("{}\n{out}", printable(&job.input.to_string())))
}

fn speakers(mask: u32) -> String {
    let is_used = |bit: &usize| mask >> bit & 1 == 1;
    let names = (0..32).filter(is_used).map(|bit| match SPEAKERS.get(bit) {
        Some(name) => (*name).to_owned(),
        None => format!("unknown speaker {:#x}", 1_u32 << bit),
    });
    names.collect::<Vec<_>>().join(", ")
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speakers_have_names() {
        assert_eq!(
            speakers(0x3F),
            "front left, front right, front center, low frequencies, back left, back right"
        );
        assert_eq!(speakers(0x600), "side left, side right");
        assert_eq!(
            speakers(0x8002_0000),
            "top back right, unknown speaker 0x80000000"
        );
    }
}
