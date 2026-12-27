//! Runs CRAB inside the benchmark, in a minimal container until the real file format exists.

use crate::Result;
use crate::wav::{self, Format, Wav};
use crab_codec::{Settings, decode_frame, encode_frame};
use std::fs;
use std::path::Path;

const FRAME_SECONDS: usize = 4;

pub fn encode(input: &Path, output: &Path, settings: &Settings) -> Result<()> {
    let wav = Wav::read(input)?;
    let format = &wav.format;
    let bytes = sample_bytes(format)?;
    let count = usize::from(format.channels);
    let mut out = Vec::new();
    out.extend(format.channels.to_le_bytes());
    out.extend(format.sample_rate.to_le_bytes());
    out.extend(format.bits.to_le_bytes());
    for block in wav.data().chunks(frame_length(format) * count * bytes) {
        let samples: Vec<_> = block.chunks_exact(bytes).map(read_sample).collect();
        let channels: Vec<Vec<_>> = (0..count)
            .map(|channel| samples[channel..].iter().step_by(count).copied().collect())
            .collect();
        let slices: Vec<_> = channels.iter().map(Vec::as_slice).collect();
        let frame = encode_frame(&slices, format.bits.into(), settings);
        out.extend(u32::try_from(channels[0].len())?.to_le_bytes());
        out.extend(u32::try_from(frame.len())?.to_le_bytes());
        out.extend(frame);
    }
    Ok(fs::write(output, out)?)
}

pub fn decode(input: &Path, output: &Path) -> Result<()> {
    let bytes = fs::read(input)?;
    let mut rest = &bytes[..];
    let format = Format {
        channels: u16::from_le_bytes(take(&mut rest)?),
        sample_rate: u32::from_le_bytes(take(&mut rest)?),
        bits: u16::from_le_bytes(take(&mut rest)?),
    };
    let bytes = sample_bytes(&format)?;
    let count = usize::from(format.channels);
    let mut data = Vec::new();
    while !rest.is_empty() {
        let length = u32::from_le_bytes(take(&mut rest)?) as usize;
        let size = u32::from_le_bytes(take(&mut rest)?) as usize;
        let (frame, after) = rest.split_at_checked(size).ok_or("truncated file")?;
        rest = after;
        let channels = decode_frame(frame, count, length, format.bits.into())?;
        for at in 0..length {
            for channel in &channels {
                data.extend(&channel[at].to_le_bytes()[..bytes]);
            }
        }
    }
    Ok(wav::write(output, &format, &data)?)
}

fn frame_length(format: &Format) -> usize {
    FRAME_SECONDS * format.sample_rate as usize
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

fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    let (taken, rest) = input.split_first_chunk().ok_or("truncated file")?;
    *input = rest;
    Ok(*taken)
}
