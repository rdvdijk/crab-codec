//! Reading FLAC files.

use crate::container::MetadataBlock;
use crate::error::Error;
use crate::format::AudioFormat;
use crate::metadata::Tags;
use crate::packed::Packing;
use claxon::frame::FrameReader;
use claxon::input::BufferedReader;
use std::fmt;
use std::io::{self, BufReader, Read};

const STREAM_INFO: u8 = 0;
const APPLICATION: u8 = 2;
const TAGS: u8 = 4;
const CUE_SHEET: u8 = 5;
const PICTURE: u8 = 6;

/// The speakers of 1 to 8 channels, unless a tag says otherwise.
const CHANNEL_MASKS: [u32; 8] = [0x4, 0x3, 0x7, 0x33, 0x607, 0x60F, 0x70F, 0x63F];
const CHANNEL_MASK_TAG: &str = "WAVEFORMATEXTENSIBLE_CHANNEL_MASK";

/// Tries again after an interruption, which `claxon` would report as an error.
struct Retry<R>(R);

impl<R: Read> Read for Retry<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }
}

/// Reads a FLAC file.
///
/// Rare features are not supported: Rice partitions with an escape code, and bit depths that only
/// the start of the file mentions. A change of the sample rate halfway is not noticed.
///
/// The input is read in large pieces, so it does not need a buffer.
pub struct FlacReader<R: Read> {
    frames: FrameReader<BufferedReader<BufReader<Retry<R>>>>,
    format: AudioFormat,
    metadata: Vec<MetadataBlock>,
    skipped_blocks: usize,
    /// 0 if unknown.
    total_samples: u64,
    /// All zeros if unknown.
    md5: [u8; 16],
    hasher: md5::Context,
    read_samples: u64,
    buffer: Vec<i32>,
    finished: bool,
}

impl<R: Read> fmt::Debug for FlacReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("FlacReader")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

impl<R: Read> FlacReader<R> {
    /// Reads the start of a file, up to the audio.
    ///
    /// # Errors
    ///
    /// If reading fails, or if this is not a FLAC file with audio that CRAB supports.
    pub fn new(input: R) -> Result<Self, Error> {
        let mut input = BufReader::new(Retry(input));
        let mut magic: [u8; 4] = bytes(&mut input)?;
        if magic.starts_with(b"ID3") {
            skip_id3(&mut input)?;
            magic = bytes(&mut input)?;
        }
        if magic != *b"fLaC" {
            return Err(Error::InvalidFlac(
                "it does not start like a FLAC file".into(),
            ));
        }

        let mut stream_info = None;
        let mut metadata = Vec::new();
        let mut skipped_blocks = 0;
        loop {
            let [kind, length @ ..]: [u8; 4] = bytes(&mut input)?;
            let length = u32::from_be_bytes([0, length[0], length[1], length[2]]);
            let mut data = Vec::new();
            input.by_ref().take(length.into()).read_to_end(&mut data)?;
            if data.len() < length as usize {
                return Err(too_short());
            }
            let is_last = kind & 0x80 != 0;
            let kind = match kind & 0x7F {
                STREAM_INFO => {
                    stream_info = data.first_chunk::<34>().copied();
                    None
                }
                TAGS => Some(MetadataBlock::TAGS),
                PICTURE => Some(MetadataBlock::PICTURE),
                CUE_SHEET => Some(MetadataBlock::CUE_SHEET),
                APPLICATION => {
                    skipped_blocks += 1;
                    None
                }
                _ => None,
            };
            metadata.extend(kind.map(|kind| MetadataBlock { kind, data }));
            if is_last {
                break;
            }
        }
        let info = stream_info
            .ok_or_else(|| Error::InvalidFlac("it has no description of the audio".into()))?;
        let fields = u64::from_be_bytes(*info[10..].first_chunk().expect("the size is fixed"));
        let mut format = AudioFormat::new(
            (fields >> 44) as u32,
            (fields >> 41 & 7) as u8 + 1,
            (fields >> 36 & 31) as u8 + 1,
        );
        format.check()?;
        format.channel_mask = channel_mask(&metadata)
            .unwrap_or_else(|| CHANNEL_MASKS[usize::from(format.channels) - 1]);

        Ok(Self {
            frames: FrameReader::new(BufferedReader::new(input)),
            format,
            metadata,
            skipped_blocks,
            total_samples: fields & ((1 << 36) - 1),
            md5: *info.last_chunk().expect("the size is fixed"),
            hasher: md5::Context::new(),
            read_samples: 0,
            buffer: Vec::new(),
            finished: false,
        })
    }

    /// The properties of the audio.
    pub fn format(&self) -> AudioFormat {
        self.format
    }

    /// The number of samples per channel, if the file says so.
    pub fn total_samples(&self) -> Option<u64> {
        (self.total_samples > 0).then_some(self.total_samples)
    }

    /// The tags, pictures and cue sheets, ready to be stored in a `.crab` file.
    pub fn metadata(&self) -> &[MetadataBlock] {
        &self.metadata
    }

    /// The number of blocks with data of other programs, which CRAB does not store.
    pub fn skipped_blocks(&self) -> usize {
        self.skipped_blocks
    }

    /// Reads the next interleaved samples, or returns `None` at the end.
    ///
    /// The last call compares the audio with the MD5 hash in the file, if there is one.
    ///
    /// # Errors
    ///
    /// If reading fails, or if the file is damaged or uses a feature that is not supported.
    pub fn read(&mut self) -> Result<Option<Vec<i32>>, Error> {
        if self.finished {
            return Ok(None);
        }
        // Some files have other data after the audio.
        let is_complete = self.total_samples > 0 && self.read_samples >= self.total_samples;
        let block = if is_complete {
            None
        } else {
            let buffer = std::mem::take(&mut self.buffer);
            self.frames.read_next_or_eof(buffer).map_err(from_claxon)?
        };
        let Some(block) = block else {
            self.finished = true;
            return self.check_audio().map(|()| None);
        };

        let channels = u32::from(self.format.channels);
        if block.channels() != channels {
            return Err(Error::InvalidFlac("the number of channels changes".into()));
        }
        let mut samples = vec![0; (block.duration() * channels) as usize];
        for channel in 0..channels {
            let outputs = samples[channel as usize..].iter_mut();
            for (output, sample) in outputs
                .step_by(channels as usize)
                .zip(block.channel(channel))
            {
                *output = *sample;
            }
        }
        self.read_samples += u64::from(block.duration());
        self.buffer = block.into_buffer();

        let mut bytes = Vec::new();
        Packing::new(&self.format).pack(&samples, &mut bytes);
        self.hasher.consume(bytes);
        Ok(Some(samples))
    }

    fn check_audio(&self) -> Result<(), Error> {
        if self.total_samples > 0 && self.read_samples != self.total_samples {
            return Err(Error::InvalidFlac("some audio is missing".into()));
        }
        let has_md5 = self.md5 != [0; 16];
        if has_md5 && self.hasher.clone().finalize().0 != self.md5 {
            return Err(Error::InvalidFlac(
                "the audio does not match its MD5 hash".into(),
            ));
        }
        Ok(())
    }
}

fn channel_mask(metadata: &[MetadataBlock]) -> Option<u32> {
    let tags = metadata
        .iter()
        .find(|block| block.kind == MetadataBlock::TAGS)?;
    let tags = Tags::parse(&tags.data)?;
    let digits = tags.get(CHANNEL_MASK_TAG).next()?.strip_prefix("0x")?;
    u32::from_str_radix(digits, 16).ok()
}

/// Skips the ID3v2 tags that some programs put before the file, after their first 4 bytes.
fn skip_id3(input: &mut impl Read) -> Result<(), Error> {
    const HAS_FOOTER: u8 = 0x10;
    let [_, flags, size @ ..]: [u8; 6] = bytes(input)?;
    let size = size
        .iter()
        .fold(0, |size, &byte| size << 7 | u64::from(byte & 0x7F));
    let footer = if flags & HAS_FOOTER != 0 { 10 } else { 0 };
    io::copy(&mut input.take(size + footer), &mut io::sink())?;
    Ok(())
}

fn bytes<const N: usize>(input: &mut impl Read) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            too_short()
        } else {
            error.into()
        }
    })?;
    Ok(bytes)
}

fn too_short() -> Error {
    Error::InvalidFlac("it ends too early".into())
}

fn from_claxon(error: claxon::Error) -> Error {
    match error {
        claxon::Error::IoError(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            too_short()
        }
        claxon::Error::IoError(error) => error.into(),
        claxon::Error::FormatError(reason) => Error::InvalidFlac(reason.into()),
        claxon::Error::Unsupported(_) => {
            Error::UnsupportedAudio("the FLAC file uses a rare feature that is not supported")
        }
    }
}
