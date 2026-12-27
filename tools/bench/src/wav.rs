//! Just enough WAV support to cut excerpts and compare decoded audio.

use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits: u16,
}

impl Format {
    fn frame_bytes(&self) -> usize {
        usize::from(self.channels) * usize::from(self.bits.div_ceil(8))
    }
}

pub struct Wav {
    pub format: Format,
    bytes: Vec<u8>,
    data: Range<usize>,
}

impl Wav {
    pub fn read(path: &Path) -> io::Result<Self> {
        Self::parse(fs::read(path)?)
            .map_err(|message| io::Error::other(format!("{}: {message}", path.display())))
    }

    fn parse(bytes: Vec<u8>) -> Result<Self, &'static str> {
        if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
            return Err("not a WAV file");
        }
        let mut format = None;
        let mut at = 12;
        while let Some(header) = bytes.get(at..at + 8) {
            let start = at + 8;
            let size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
            match &header[0..4] {
                b"fmt " => {
                    let fmt = bytes.get(start..start + 16).ok_or("truncated fmt chunk")?;
                    let u16_at = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
                    format = Some(Format {
                        channels: u16_at(2),
                        sample_rate: u32::from_le_bytes(fmt[4..8].try_into().unwrap()),
                        bits: u16_at(14),
                    });
                }
                b"data" => {
                    let format = format.ok_or("data chunk before fmt chunk")?;
                    let data = start..start + size;
                    if data.end > bytes.len() {
                        return Err("truncated data chunk");
                    }
                    return Ok(Self {
                        format,
                        bytes,
                        data,
                    });
                }
                _ => {}
            }
            at = start + size + size % 2;
        }
        Err("no data chunk")
    }

    pub fn data(&self) -> &[u8] {
        &self.bytes[self.data.clone()]
    }

    pub fn seconds(&self) -> f64 {
        let frames = self.data().len() / self.format.frame_bytes();
        frames as f64 / f64::from(self.format.sample_rate)
    }

    /// Up to `seconds` of audio, taken from 40% into the recording to avoid quiet openings.
    pub fn excerpt(&self, seconds: usize) -> &[u8] {
        let frame = self.format.frame_bytes();
        let total = self.data().len() / frame;
        let wanted = (seconds * self.format.sample_rate as usize).min(total);
        let start = (total * 2 / 5).min(total - wanted);
        &self.data()[start * frame..(start + wanted) * frame]
    }

    /// Up to `seconds` of audio from the start.
    pub fn start(&self, seconds: usize) -> &[u8] {
        let bytes = seconds * self.format.sample_rate as usize * self.format.frame_bytes();
        &self.data()[..bytes.min(self.data().len())]
    }
}

/// Writes a WAV file with a plain 44-byte header and no other chunks.
pub fn write(path: &Path, format: &Format, data: &[u8]) -> io::Result<()> {
    let size = u32::try_from(data.len()).map_err(io::Error::other)?;
    let frame = format.frame_bytes();
    let mut header = Vec::with_capacity(44);
    header.extend(b"RIFF");
    header.extend((size + 36 + size % 2).to_le_bytes());
    header.extend(b"WAVEfmt ");
    header.extend(16_u32.to_le_bytes());
    header.extend(1_u16.to_le_bytes());
    header.extend(format.channels.to_le_bytes());
    header.extend(format.sample_rate.to_le_bytes());
    header.extend((format.sample_rate * frame as u32).to_le_bytes());
    header.extend((frame as u16).to_le_bytes());
    header.extend(format.bits.to_le_bytes());
    header.extend(b"data");
    header.extend(size.to_le_bytes());

    let mut file = fs::File::create(path)?;
    file.write_all(&header)?;
    file.write_all(data)?;
    file.write_all(&[0][..data.len() % 2])
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format {
        channels: 1,
        sample_rate: 10,
        bits: 8,
    };

    fn parse_written(data: &[u8]) -> Wav {
        let name = format!("crab-bench-{}-{}.wav", std::process::id(), data.len());
        let path = std::env::temp_dir().join(name);
        write(&path, &FORMAT, data).unwrap();
        let wav = Wav::read(&path).unwrap();
        fs::remove_file(path).unwrap();
        wav
    }

    #[test]
    fn written_files_read_back() {
        for data in [&[][..], &[1], &[1, 2], &[1, 2, 3]] {
            let wav = parse_written(data);
            assert_eq!(wav.format, FORMAT);
            assert_eq!(wav.data(), data);
        }
    }

    #[test]
    fn chunks_before_the_audio_are_skipped() {
        let mut bytes = parse_written(&[7, 8, 9]).bytes;
        let odd_chunk = b"JUNK\x03\0\0\0abc\0";
        bytes.splice(12..12, odd_chunk.iter().copied());
        assert_eq!(Wav::parse(bytes).unwrap().data(), [7, 8, 9]);
    }

    #[test]
    fn truncated_audio_is_an_error() {
        let mut bytes = parse_written(&[1, 2, 3, 4]).bytes;
        bytes.pop();
        assert!(Wav::parse(bytes).is_err());
    }

    #[test]
    fn excerpts_stay_inside_the_recording() {
        let data: Vec<u8> = (0..100).collect();
        let wav = parse_written(&data);
        assert_eq!(wav.excerpt(2), &data[40..60]);
        assert_eq!(wav.excerpt(8), &data[20..100]);
        assert_eq!(wav.excerpt(99), &data[..]);
    }
}
