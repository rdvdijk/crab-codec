//! Reading audio of any supported format.

use crate::Result;
use crate::files::InputFile;
use crab_codec::{AudioFormat, Error, FlacReader, MetadataBlock, WavReader};
use std::fs::File;
use std::io::Read;

pub enum AudioReader<'a> {
    Wav(Box<WavReader<&'a File>>),
    Flac(Box<FlacReader<&'a File>>),
    Raw(RawReader<'a>),
}

pub struct RawReader<'a> {
    file: &'a File,
    format: AudioFormat,
    total_samples: u64,
}

impl<'a> AudioReader<'a> {
    pub fn open(input: &'a mut InputFile, raw_format: Option<AudioFormat>) -> Result<Self> {
        let start = input.first_bytes()?;
        if let Some(format) = raw_format {
            if matches!(&start[..], b"RIFF" | b"RF64" | b"BW64" | b"fLaC" | b"CRAB") {
                return Err("this is not raw audio, so leave out --raw-format".into());
            }
            let length = input.file.metadata()?.len();
            let moment_bytes = moment_bytes(format);
            if moment_bytes == 0 || !length.is_multiple_of(moment_bytes) {
                return Err("the size does not fit the number of channels and bits".into());
            }
            return Ok(Self::Raw(RawReader {
                file: &input.file,
                format,
                total_samples: length / moment_bytes,
            }));
        }
        let file = &input.file;
        match &start[..] {
            b"RIFF" | b"RF64" | b"BW64" => Ok(Self::Wav(Box::new(WavReader::new(file)?))),
            b"fLaC" | [b'I', b'D', b'3', _] => Ok(Self::Flac(Box::new(FlacReader::new(file)?))),
            b"CRAB" => Err("this is already a CRAB file".into()),
            _ => Err("not a WAV or FLAC file. Use --raw-format for raw audio".into()),
        }
    }

    pub fn format(&self) -> AudioFormat {
        match self {
            Self::Wav(wav) => wav.format(),
            Self::Flac(flac) => flac.format(),
            Self::Raw(raw) => raw.format,
        }
    }

    /// `None` if the file does not say it.
    pub fn total_samples(&self) -> Option<u64> {
        match self {
            Self::Wav(wav) => Some(wav.total_samples()),
            Self::Flac(flac) => flac.total_samples(),
            Self::Raw(raw) => Some(raw.total_samples),
        }
    }

    pub fn metadata(&self, keep_wav_data: bool) -> Result<Vec<MetadataBlock>> {
        Ok(match self {
            Self::Wav(wav) => {
                let tags = wav.tags().map(|tags| tags.to_block()).transpose()?;
                let original = keep_wav_data.then(|| wav.original_file());
                // First, so that changes to the tags never have to move it.
                original.into_iter().chain(tags).collect()
            }
            Self::Flac(flac) => flac.metadata().to_vec(),
            Self::Raw(_) => Vec::new(),
        })
    }

    /// The next interleaved samples, or `None` at the end.
    pub fn read(&mut self) -> std::result::Result<Option<Vec<i32>>, Error> {
        match self {
            Self::Wav(wav) => wav.read(),
            Self::Flac(flac) => flac.read(),
            Self::Raw(raw) => raw.read(),
        }
    }
}

impl RawReader<'_> {
    fn read(&mut self) -> std::result::Result<Option<Vec<i32>>, Error> {
        let sample_bytes = sample_bytes(self.format) as usize;
        let mut bytes = Vec::new();
        let limit = (sample_bytes << 15) as u64;
        self.file.take(limit).read_to_end(&mut bytes)?;
        let samples = bytes.chunks_exact(sample_bytes).map(|bytes| {
            let mut sample = [0; 4];
            sample[4 - sample_bytes..].copy_from_slice(bytes);
            i32::from_le_bytes(sample) >> (32 - 8 * sample_bytes)
        });
        Ok((!bytes.is_empty()).then(|| samples.collect()))
    }
}

pub fn sample_bytes(format: AudioFormat) -> u64 {
    format.bits.div_ceil(8).into()
}

/// The size of one sample of every channel.
pub fn moment_bytes(format: AudioFormat) -> u64 {
    sample_bytes(format) * u64::from(format.channels)
}

/// Samples in the form of raw audio, which FLAC calculates its MD5 hash over.
pub fn to_raw(samples: &[i32], format: AudioFormat) -> Vec<u8> {
    let sample_bytes = sample_bytes(format) as usize;
    let mut out = Vec::with_capacity(samples.len() * sample_bytes);
    for sample in samples {
        out.extend(&sample.to_le_bytes()[..sample_bytes]);
    }
    out
}
