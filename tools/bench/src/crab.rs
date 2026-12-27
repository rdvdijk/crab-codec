//! Runs CRAB inside the benchmark, until the command-line tool can do it.

use crate::Result;
use crate::wav::{self, Format, Wav};
use crab_codec::{AudioFormat, Decoder, Encoder, EncoderOptions, Settings};
use std::fs::File;
use std::path::Path;

pub fn encode(input: &Path, output: &Path, settings: &Settings) -> Result<()> {
    let wav = Wav::read(input)?;
    let bytes = sample_bytes(&wav.format)?;
    let format = audio_format(&wav.format)?;
    let mut options = EncoderOptions::default();
    options.settings = settings.clone();
    let mut encoder = Encoder::with_options(File::create(output)?, format, options)?;
    for piece in wav.data().chunks(bytes << 16) {
        let samples: Vec<_> = piece.chunks_exact(bytes).map(read_sample).collect();
        encoder.write(&samples)?;
    }
    encoder.finish()?;
    Ok(())
}

pub fn decode(input: &Path, output: &Path) -> Result<()> {
    let mut decoder = Decoder::new(File::open(input)?)?;
    let audio = decoder.format();
    let format = Format {
        channels: audio.channels.into(),
        sample_rate: audio.sample_rate,
        bits: audio.bits.into(),
    };
    let bytes = sample_bytes(&format)?;
    let mut data = Vec::new();
    while let Some(block) = decoder.read()? {
        for sample in block.samples {
            data.extend(&sample.to_le_bytes()[..bytes]);
        }
    }
    Ok(wav::write(output, &format, &data)?)
}

pub fn read_samples(wav: &Wav) -> Result<(AudioFormat, Vec<i32>)> {
    let bytes = sample_bytes(&wav.format)?;
    let samples = wav.data().chunks_exact(bytes).map(read_sample).collect();
    Ok((audio_format(&wav.format)?, samples))
}

fn audio_format(format: &Format) -> Result<AudioFormat> {
    Ok(AudioFormat::new(
        format.sample_rate,
        format.channels.try_into()?,
        format.bits.try_into()?,
    ))
}

fn sample_bytes(format: &Format) -> Result<usize> {
    match format.bits {
        16 | 24 => Ok(usize::from(format.bits / 8)),
        bits => Err(format!("{bits}-bit audio is not supported").into()),
    }
}

fn read_sample(bytes: &[u8]) -> i32 {
    let mut word = [0; 4];
    word[4 - bytes.len()..].copy_from_slice(bytes);
    i32::from_le_bytes(word) >> (32 - 8 * bytes.len())
}
