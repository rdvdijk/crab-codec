//! Reads WAV samples for the parts of the benchmark that call the library directly.

use crate::Result;
use crate::wav::{Format, Wav};
use crab_codec::AudioFormat;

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
