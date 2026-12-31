//! Reading WAV files, and writing them exactly as they were.

use crate::container::MetadataBlock;
use crate::decoder::Decoder;
use crate::error::Error;
use crate::format::AudioFormat;
use crate::metadata::Tags;
use crate::original::OriginalWav;
use crate::packed::{Packing, write_samples};
use std::fmt;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};

const RIFF: [u8; 4] = *b"RIFF";
/// Files of more than 4 GB, and the later name for the same thing.
const RIFF_64: [[u8; 4]; 2] = [*b"RF64", *b"BW64"];
const PCM: u16 = 1;
const EXTENSIBLE: u16 = 0xFFFE;
/// Follows the format tag in the identifier of an extensible format.
const FORMAT_GUID_END: [u8; 14] = *b"\0\0\0\0\x10\0\x80\0\0\xAA\0\x38\x9B\x71";
/// The largest amount of data outside the audio, because it is kept in memory.
const MAX_OTHER_BYTES: u64 = 1 << 28;
const CHUNK: usize = 1 << 17;

/// Reads a WAV file, including RF64 files.
///
/// The input is read in large pieces, so it does not need a buffer.
pub struct WavReader<R> {
    input: R,
    layout: Layout,
    original: OriginalWav,
    /// Bytes of audio that were not read yet.
    remaining: u64,
}

struct Layout {
    format: AudioFormat,
    sample_bytes: usize,
    audio_start: u64,
    audio_bytes: u64,
    /// The first chunk after the audio.
    next_chunk: u64,
}

impl<R> fmt::Debug for WavReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("WavReader")
            .field("format", &self.layout.format)
            .finish_non_exhaustive()
    }
}

impl<R: Read + Seek> WavReader<R> {
    /// Reads the whole file once, to find out whether it can be restored exactly.
    ///
    /// # Errors
    ///
    /// If reading fails, or if this is not a WAV file with audio that CRAB supports.
    pub fn new(mut input: R) -> Result<Self, Error> {
        let length = input.seek(SeekFrom::End(0))?;
        input.rewind()?;
        let layout = Layout::read(&mut BufReader::new(&mut input), length)?;
        if length - layout.audio_bytes > MAX_OTHER_BYTES {
            return Err(Error::InvalidWav(
                "it has more than 256 MiB of data outside the audio",
            ));
        }

        input.rewind()?;
        let mut hasher = blake3::Hasher::new();
        let mut before_audio = vec![0; layout.audio_start as usize];
        input.read_exact(&mut before_audio)?;
        hasher.update(&before_audio);
        let mut remaining = layout.audio_bytes;
        while let Some(bytes) = read_audio(&mut input, &mut remaining, &layout)? {
            hasher.update(&bytes);
            if layout.sample_bytes == 4 && bytes.iter().step_by(4).any(|&byte| byte != 0) {
                return Err(Error::UnsupportedAudio(
                    "audio with more than 24 bits is not supported",
                ));
            }
        }
        let mut after_audio = Vec::new();
        input.read_to_end(&mut after_audio)?;
        hasher.update(&after_audio);
        input.seek(SeekFrom::Start(layout.audio_start))?;

        Ok(Self {
            input,
            remaining: layout.audio_bytes,
            original: OriginalWav {
                sample_bytes: layout.sample_bytes,
                hash: hasher.finalize().into(),
                before_audio,
                after_audio,
            },
            layout,
        })
    }

    /// The properties of the audio.
    pub fn format(&self) -> AudioFormat {
        self.layout.format
    }

    /// The number of samples per channel.
    pub fn total_samples(&self) -> u64 {
        self.layout.audio_bytes / self.layout.moment_bytes()
    }

    /// The block that makes it possible to restore this file byte for byte.
    pub fn original_file(&self) -> MetadataBlock {
        self.original.to_block()
    }

    /// The tags in the file, if there are any.
    pub fn tags(&self) -> Option<Tags> {
        let mut tags = Tags::new();
        let after = (self.layout.next_chunk - self.layout.audio_start - self.layout.audio_bytes)
            .min(self.original.after_audio.len() as u64);
        add_tags(&mut tags, self.original.before_audio.get(12..)?);
        add_tags(&mut tags, &self.original.after_audio[after as usize..]);
        let has_tags = tags.iter().next().is_some();
        has_tags.then_some(tags)
    }

    /// Reads the next interleaved samples, or returns `None` at the end.
    ///
    /// # Errors
    ///
    /// Only if reading fails.
    pub fn read(&mut self) -> Result<Option<Vec<i32>>, Error> {
        let bytes = read_audio(&mut self.input, &mut self.remaining, &self.layout)?;
        let size = self.layout.sample_bytes;
        let shift = 32 - u32::from(self.layout.format.bits);
        Ok(bytes.map(|bytes| {
            let samples = bytes.chunks_exact(size).map(|bytes| {
                let mut sample = [0; 4];
                sample[4 - size..].copy_from_slice(bytes);
                if size == 1 {
                    sample[3] ^= 0x80;
                }
                i32::from_le_bytes(sample) >> shift
            });
            samples.collect()
        }))
    }
}

fn read_audio(
    input: &mut impl Read,
    remaining: &mut u64,
    layout: &Layout,
) -> io::Result<Option<Vec<u8>>> {
    let whole = CHUNK as u64 / layout.moment_bytes() * layout.moment_bytes();
    let count = whole.min(*remaining);
    if count == 0 {
        return Ok(None);
    }
    let mut bytes = vec![0; count as usize];
    input.read_exact(&mut bytes)?;
    *remaining -= count;
    Ok(Some(bytes))
}

impl Layout {
    /// The size of one sample for every channel.
    fn moment_bytes(&self) -> u64 {
        self.sample_bytes as u64 * u64::from(self.format.channels)
    }

    fn read(input: &mut (impl Read + Seek), length: u64) -> Result<Self, Error> {
        let [riff, size, wave] = read_words(input)?.ok_or(Error::InvalidWav("it is too short"))?;
        if wave != *b"WAVE" || (riff != RIFF && !RIFF_64.contains(&riff)) {
            return Err(Error::InvalidWav("it does not start like a WAV file"));
        }
        let mut file_size = u64::from(u32::from_le_bytes(size));
        let mut size_64 = None;
        let mut format = None;
        loop {
            let [id, size] = read_words(input)?.ok_or(Error::InvalidWav("it has no audio"))?;
            let mut size = u64::from(u32::from_le_bytes(size));
            let start = input.stream_position()?;
            if id == *b"data" {
                let (format, sample_bytes) =
                    format.ok_or(Error::InvalidWav("its format is missing or comes too late"))?;
                if let Some(size_64) = size_64
                    && size == u64::from(u32::MAX)
                {
                    size = size_64;
                }
                // Some programs fill in the sizes last, and never do so if they are stopped.
                if size == 0 && file_size == 0 {
                    size = u64::MAX;
                }
                let mut layout = Self {
                    format,
                    sample_bytes,
                    audio_start: start,
                    audio_bytes: 0,
                    next_chunk: start.saturating_add(size).saturating_add(size % 2),
                };
                let present = size.min(length - start);
                layout.audio_bytes = present - present % layout.moment_bytes();
                return Ok(layout);
            }
            if id == *b"ds64" && RIFF_64.contains(&riff) && size_64.is_none() {
                let fields = read_words::<4>(input)?.ok_or(Error::InvalidWav("it is too short"))?;
                let number = |low: usize| {
                    u64::from(u32::from_le_bytes(fields[low]))
                        | u64::from(u32::from_le_bytes(fields[low + 1])) << 32
                };
                file_size = number(0);
                size_64 = Some(number(2));
            } else if id == *b"fmt " && format.is_none() {
                let mut fields = Vec::new();
                input.by_ref().take(size.min(40)).read_to_end(&mut fields)?;
                format = Some(parse_format(&fields)?);
            }
            // Stays below 2^63, because the position is inside the file.
            let next = start + size + size % 2;
            let position = input.stream_position()?;
            // Unlike `seek`, this keeps the buffer, which matters for a file with many tiny chunks.
            input.seek_relative(next as i64 - position as i64)?;
        }
    }
}

/// Returns `None` at the end of the file.
fn read_words<const N: usize>(input: &mut impl Read) -> io::Result<Option<[[u8; 4]; N]>> {
    let mut words = [[0; 4]; N];
    match input.read_exact(words.as_flattened_mut()) {
        Ok(()) => Ok(Some(words)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}

/// The audio format and the bytes per sample.
fn parse_format(fields: &[u8]) -> Result<(AudioFormat, usize), Error> {
    let number = |at: usize| {
        let bytes = fields.get(at..at + 2);
        bytes.map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
    };
    let long = |at| Some(u32::from(number(at)?) | u32::from(number(at + 2)?) << 16);
    let invalid = Error::InvalidWav("its format is not described correctly");
    let (Some(mut tag), Some(channels), Some(sample_rate), Some(moment_bytes)) =
        (number(0), number(2), long(4), number(12))
    else {
        return Err(invalid);
    };
    let mut channel_mask = 0;
    if tag == EXTENSIBLE {
        let (Some(mask), Some(sub_format)) = (long(20), number(24)) else {
            return Err(invalid);
        };
        if fields.get(26..40) == Some(&FORMAT_GUID_END) {
            tag = sub_format;
            channel_mask = mask;
        }
    }
    if tag != PCM {
        return Err(Error::UnsupportedAudio(
            "only WAV files with integer PCM audio are supported",
        ));
    }
    let channels = u8::try_from(channels).unwrap_or(u8::MAX);
    let mut format = AudioFormat::new(sample_rate, channels, 8);
    format.channel_mask = channel_mask;
    format.check()?;
    // The stated bit depth is not used. Fewer bits than fit in the bytes leave the lowest ones
    // unused, which costs nothing, and some files use them anyway.
    let sample_bytes = moment_bytes / u16::from(channels);
    if !(1..=4).contains(&sample_bytes) || !moment_bytes.is_multiple_of(u16::from(channels)) {
        return Err(invalid);
    }
    format.bits = (sample_bytes * 8).min(24) as u8;
    Ok((format, sample_bytes.into()))
}

/// Adds the tags from the `LIST` chunks of type `INFO`.
fn add_tags(tags: &mut Tags, chunks: &[u8]) {
    let lists = Chunks(chunks).filter(|(id, _)| id == b"LIST");
    for list in lists.filter_map(|(_, data)| data.strip_prefix(b"INFO")) {
        for (id, text) in Chunks(list) {
            let name = match &id {
                b"INAM" => "TITLE",
                b"IART" => "ARTIST",
                b"IPRD" => "ALBUM",
                b"ICRD" => "DATE",
                b"IGNR" => "GENRE",
                b"ICMT" => "COMMENT",
                b"ITRK" | b"IPRT" => "TRACKNUMBER",
                b"ICOP" => "COPYRIGHT",
                _ => continue,
            };
            let text = text.split(|&byte| byte == 0).next().unwrap_or_default();
            // The encoding is not recorded. Old programs mostly used Latin-1.
            let text = str::from_utf8(text).map_or_else(
                |_| text.iter().copied().map(char::from).collect(),
                str::to_owned,
            );
            if !text.trim().is_empty() {
                tags.add(name, text.trim())
                    .expect("the names above are valid");
            }
        }
    }
}

/// The identifiers and contents of RIFF chunks. The last one may be cut off.
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = ([u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, rest) = self.0.split_first_chunk()?;
        let (size, rest) = rest.split_first_chunk()?;
        let size = u32::from_le_bytes(*size) as usize;
        let data = &rest[..size.min(rest.len())];
        self.0 = rest.get(size.next_multiple_of(2)..).unwrap_or_default();
        Some((*id, data))
    }
}

/// What [`write_wav`] wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavOutput {
    /// The WAV file that was encoded, byte for byte.
    Original,
    /// A WAV file with the same audio, because the original was not a WAV file, was not stored, or
    /// could not be restored completely.
    New,
}

/// Decodes a whole file to WAV, and restores the original WAV file if it was stored.
///
/// # Errors
///
/// If reading or writing fails, or if the file is damaged. The output is only valid if this succeeds,
/// or fails with [`Error::DamagedEnd`].
pub fn write_wav<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    output: impl Write,
) -> Result<WavOutput, Error> {
    let format = decoder.format();
    let original = decoder
        .metadata_block(MetadataBlock::ORIGINAL_FILE)
        .map(|block| OriginalWav::parse(&block.data, format.bits).ok_or(Error::DamagedMetadata))
        .transpose()?;
    // A damaged block may be the one that restores the original.
    if original.is_none() && !decoder.metadata_is_intact() {
        return Err(Error::DamagedMetadata);
    }
    let mut end_is_damaged = false;
    let mut on_error = |error| {
        end_is_damaged = matches!(error, Error::DamagedEnd);
        if end_is_damaged { Ok(()) } else { Err(error) }
    };
    let written = match original {
        Some(original) => {
            if !write_original(decoder, output, &original, &mut on_error)? {
                return Err(Error::OriginalMismatch);
            }
            WavOutput::Original
        }
        None => {
            write_new(decoder, output, &mut on_error)?;
            WavOutput::New
        }
    };
    if end_is_damaged {
        return Err(Error::DamagedEnd);
    }
    Ok(written)
}

/// Writes the original file, and returns whether the result is the same. If `on_error` accepts a
/// problem, the missing audio becomes silence.
fn write_original<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    mut output: impl Write,
    original: &OriginalWav,
    mut on_error: impl FnMut(Error) -> Result<(), Error>,
) -> Result<bool, Error> {
    let format = decoder.format();
    let bits = format.bits;

    decoder.seek(0)?;
    let mut hasher = blake3::Hasher::new();
    let mut is_complete = true;
    let mut write = |output: &mut dyn Write, bytes: &[u8]| {
        hasher.update(bytes);
        output.write_all(bytes)
    };
    write(&mut output, &original.before_audio)?;
    loop {
        match decoder.read() {
            Ok(Some(block)) => {
                let bytes = to_bytes(&block.samples, bits, original.sample_bytes);
                write(&mut output, &bytes)?;
            }
            Ok(None) => break,
            Err(error) => {
                let missing = missing_values(&error, &format);
                is_complete &= missing == 0;
                on_error(error)?;
                write_silence(&mut output, missing, bits, original.sample_bytes)?;
            }
        }
    }
    write(&mut output, &original.after_audio)?;
    output.flush()?;
    Ok(is_complete && hasher.finalize() == original.hash)
}

/// The number of samples in all channels that a problem leaves out.
fn missing_values(error: &Error, format: &AudioFormat) -> u64 {
    match error {
        Error::DamagedAudio { start, end } => {
            (end - start).saturating_mul(u64::from(format.channels))
        }
        _ => 0,
    }
}

/// Decodes what is left of a damaged file to a WAV file, with silence for the missing parts.
///
/// If the other data of the original WAV file is intact, and the length of the audio is known, that
/// data is written too. The result is [`WavOutput::Original`] only if it is the same as the
/// original, byte for byte.
///
/// `report` gets every problem that is found.
///
/// # Errors
///
/// Only if reading or writing fails.
pub fn salvage_wav<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    output: impl Write,
    mut report: impl FnMut(Error),
) -> Result<WavOutput, Error> {
    let mut lost_audio = false;
    let mut on_error = |error| {
        if matches!(error, Error::Io(_)) {
            return Err(error);
        }
        lost_audio |= !matches!(error, Error::DamagedEnd);
        report(error);
        Ok(())
    };
    let bits = decoder.format().bits;
    let original = decoder
        .metadata_block(MetadataBlock::ORIGINAL_FILE)
        .and_then(|block| OriginalWav::parse(&block.data, bits));
    // The sizes in the original header are wrong for audio that ends too early.
    let length_is_known = original.is_some() && decoder.audio_hash()?.is_some();
    let Some(original) = original.filter(|_| length_is_known) else {
        write_new(decoder, output, on_error)?;
        return Ok(WavOutput::New);
    };
    if write_original(decoder, output, &original, &mut on_error)? {
        return Ok(WavOutput::Original);
    }
    if !lost_audio {
        report(Error::OriginalMismatch);
    }
    Ok(WavOutput::New)
}

/// Decodes to a new WAV file. If `on_error` accepts a problem, the missing audio becomes silence.
fn write_new<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    mut output: impl Write,
    mut on_error: impl FnMut(Error) -> Result<(), Error>,
) -> Result<(), Error> {
    let format = decoder.format();
    let packing = Packing::new(&format);
    let (sample_bytes, moment_bytes) = (packing.sample_bytes(), packing.moment_bytes() as u64);
    decoder.seek(0)?;
    let audio_bytes = decoder
        .total_samples()?
        .checked_mul(moment_bytes)
        .ok_or(Error::Incomplete)?;
    output.write_all(&new_header(&format, audio_bytes))?;
    loop {
        match decoder.read() {
            Ok(Some(block)) => {
                output.write_all(&to_bytes(&block.samples, format.bits, sample_bytes))?;
            }
            Ok(None) => break,
            Err(error) => {
                let missing = missing_values(&error, &format);
                on_error(error)?;
                write_silence(&mut output, missing, format.bits, sample_bytes)?;
            }
        }
    }
    output.write_all(&[0][..(audio_bytes % 2) as usize])?;
    output.flush()?;
    Ok(())
}

fn write_silence(
    output: &mut impl Write,
    samples: u64,
    bits: u8,
    sample_bytes: usize,
) -> io::Result<()> {
    let silence = to_bytes(&[0; 1 << 12], bits, sample_bytes);
    let bytes = samples.saturating_mul(sample_bytes as u64);
    io::copy(&mut Repeated(&silence).take(bytes), output)?;
    Ok(())
}

/// Endless copies of bytes that are all the same.
struct Repeated<'a>(&'a [u8]);

impl Read for Repeated<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = out.len().min(self.0.len());
        out[..count].copy_from_slice(&self.0[..count]);
        Ok(count)
    }
}

fn to_bytes(samples: &[i32], bits: u8, sample_bytes: usize) -> Vec<u8> {
    let shift = 8 * sample_bytes as u32 - u32::from(bits);
    let mut out = Vec::new();
    let samples = samples.iter().map(|sample| sample << shift);
    write_samples(samples, sample_bytes, &mut out);
    if sample_bytes == 1 {
        for byte in &mut out {
            *byte ^= 0x80;
        }
    }
    out
}

fn new_header(format: &AudioFormat, audio_bytes: u64) -> Vec<u8> {
    let sample_bytes = u16::from(format.bits.div_ceil(8));
    let channels = u16::from(format.channels);
    let moment_bytes = channels * sample_bytes;
    let usual_mask = match channels {
        1 => 4,
        2 => 3,
        _ => 0,
    };
    let is_simple = channels <= 2
        && matches!(format.bits, 8 | 16)
        && [0, usual_mask].contains(&format.channel_mask);

    let mut fields = Vec::new();
    fields.extend(if is_simple { PCM } else { EXTENSIBLE }.to_le_bytes());
    fields.extend(channels.to_le_bytes());
    fields.extend(format.sample_rate.to_le_bytes());
    fields.extend((format.sample_rate * u32::from(moment_bytes)).to_le_bytes());
    fields.extend(moment_bytes.to_le_bytes());
    fields.extend((8 * sample_bytes).to_le_bytes());
    if !is_simple {
        fields.extend(22_u16.to_le_bytes());
        fields.extend(u16::from(format.bits).to_le_bytes());
        fields.extend(format.channel_mask.to_le_bytes());
        fields.extend(PCM.to_le_bytes());
        fields.extend(FORMAT_GUID_END);
    }

    // `WAVE`, the headers of the chunks `fmt ` and `data`, and the padding of the audio.
    let size = 4 + 8 + fields.len() as u64 + 8 + audio_bytes + audio_bytes % 2;
    let mut out = Vec::new();
    let mut data_size = u32::MAX;
    if let Ok(size) = u32::try_from(size) {
        out.extend(RIFF);
        out.extend(size.to_le_bytes());
        out.extend(b"WAVE");
        data_size = audio_bytes as u32;
    } else {
        const SIZES: u32 = 28;
        out.extend(RIFF_64[0]);
        out.extend(u32::MAX.to_le_bytes());
        out.extend(b"WAVEds64");
        out.extend(SIZES.to_le_bytes());
        out.extend((size + 8 + u64::from(SIZES)).to_le_bytes());
        out.extend(audio_bytes.to_le_bytes());
        out.extend((audio_bytes / u64::from(moment_bytes)).to_le_bytes());
        out.extend(0_u32.to_le_bytes());
    }
    out.extend(b"fmt ");
    out.extend((fields.len() as u32).to_le_bytes());
    out.extend(fields);
    out.extend(b"data");
    out.extend(data_size.to_le_bytes());
    out
}
