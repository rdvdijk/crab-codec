//! The parts of a `.crab` file around the encoded audio.
//!
//! ```text
//! summary | file header | metadata blocks | end of metadata | frames | footer
//! ```
//!
//! The summary is only for people. Every other part has its own checksum. Metadata blocks and frames start with a marker, so that a reader
//! can find the next one after damage. The footer repeats the file header, because nothing can be decoded without it.
//! All integers are little-endian.

use crate::checksum::RangeChecksums;
use crate::error::Error;
use crate::format::AudioFormat;
use crate::frame::max_frame_bytes;
use crate::metadata::length;
use crate::summary;
use std::io::{self, Read, Seek, SeekFrom};

const MAGIC: [u8; 4] = *b"CRAB";
pub const VERSION: u8 = 8;
const INTEGER_SAMPLES: u8 = 0;

/// All markers start with the same bytes, so that one search finds any of them.
const MARKER_PREFIX: [u8; 3] = [0xCB, 0xA7, 0x5D];
const METADATA_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'M'];
const FRAME_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'F'];
const FOOTER_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'E'];
const FOOTER_END: [u8; 4] = *b"BARC";

/// Bounds the memory that a decoder needs. It is enough for 5 seconds at 768 kHz.
pub const MAX_FRAME_LENGTH: u32 = 1 << 22;
/// Keeps the size of the footer below 2^32 bytes.
pub const MAX_FRAMES: u32 = 1 << 29;

/// Where the metadata starts in a file.
pub const METADATA_START: usize = summary::BYTES + FileHeader::BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub format: AudioFormat,
    /// Samples per channel in each frame. Only the last frame may be shorter.
    pub frame_length: u32,
}

impl FileHeader {
    pub const BYTES: usize = 24;

    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut out = Vec::with_capacity(Self::BYTES);
        out.extend(MAGIC);
        out.extend([
            VERSION,
            INTEGER_SAMPLES,
            self.format.bits,
            self.format.channels,
        ]);
        out.extend(self.format.sample_rate.to_le_bytes());
        out.extend(self.format.channel_mask.to_le_bytes());
        out.extend(self.frame_length.to_le_bytes());
        with_checksum(out)
    }

    /// Finds the header in the first [`METADATA_START`] bytes of a file.
    pub fn parse_start(bytes: &[u8]) -> Result<Self, Error> {
        match Self::parse(bytes.get(summary::BYTES..).unwrap_or_default()) {
            Err(Error::NotCrab) if bytes.starts_with(&MAGIC) => Err(match bytes.get(4) {
                Some(b' ') | None => Error::DamagedHeader,
                // Before version 8, files started with the header.
                Some(&version) => Error::UnsupportedVersion(version),
            }),
            result => result,
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.get(..4) != Some(&MAGIC[..]) {
            return Err(Error::NotCrab);
        }
        // Another version may have a different layout, so this comes before the checksum.
        let version = *bytes.get(4).ok_or(Error::DamagedHeader)?;
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let mut fields = checked(bytes, Self::BYTES).ok_or(Error::DamagedHeader)?;
        fields.skip(5);
        let [sample_type, bits, channels] = fields.array();
        if sample_type != INTEGER_SAMPLES {
            return Err(Error::UnsupportedAudio(
                "only integer samples are supported",
            ));
        }
        let format = AudioFormat {
            bits,
            channels,
            sample_rate: fields.u32(),
            channel_mask: fields.u32(),
        };
        format.check()?;
        let frame_length = fields.u32();
        if !(1..=MAX_FRAME_LENGTH).contains(&frame_length) {
            return Err(Error::DamagedHeader);
        }
        Ok(Self {
            format,
            frame_length,
        })
    }
}

/// Data about the audio, such as tags. The meaning of `data` depends on `kind`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataBlock {
    /// From 1 to 255. The constants of this type are the kinds that have a meaning.
    pub kind: u8,
    /// Less than 4 GiB.
    pub data: Vec<u8>,
}

impl MetadataBlock {
    /// Holds [`Tags`](crate::Tags).
    pub const TAGS: u8 = 1;
    /// Holds a [`Picture`](crate::Picture).
    pub const PICTURE: u8 = 2;
    /// Holds the data of a FLAC `CUESHEET` block.
    pub const CUE_SHEET: u8 = 3;
    /// Holds what is needed to restore the file that was encoded.
    pub const ORIGINAL_FILE: u8 = 4;
    /// Leaves room for later changes.
    pub const PADDING: u8 = 5;

    /// What a block adds to the size of a file besides its data.
    pub(crate) const HEADER_BYTES: usize = 17;
    const END: u8 = 0;

    /// Room for this many bytes of later changes. See [`update_metadata`](crate::update_metadata).
    #[must_use]
    pub fn padding(bytes: usize) -> Self {
        Self {
            kind: Self::PADDING,
            data: vec![0; bytes],
        }
    }

    /// The blocks as they are stored in a file, with the end of the metadata.
    pub(crate) fn write_all(blocks: &[Self]) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        for block in blocks {
            if block.kind == Self::END {
                return Err(Error::InvalidInput("metadata blocks cannot have kind 0"));
            }
            out.extend(Self::header(block.kind, &block.data)?);
            out.extend(&block.data);
        }
        out.extend(Self::end());
        Ok(out)
    }

    /// The data follows this header.
    fn header(kind: u8, data: &[u8]) -> Result<[u8; Self::HEADER_BYTES], Error> {
        Ok(Self::header_fields(
            kind,
            length(data.len())?,
            crc32fast::hash(data),
        ))
    }

    fn end() -> [u8; Self::HEADER_BYTES] {
        Self::header_fields(Self::END, 0, 0)
    }

    fn header_fields(kind: u8, length: u32, checksum: u32) -> [u8; Self::HEADER_BYTES] {
        let mut out = METADATA_MARKER.to_vec();
        out.push(kind);
        out.extend(length.to_le_bytes());
        out.extend(checksum.to_le_bytes());
        with_checksum(out)
    }

    /// The kind, the length and the checksum of the data.
    fn parse_header(bytes: &[u8]) -> Option<(u8, usize, u32)> {
        let mut fields = checked(bytes, Self::HEADER_BYTES)?;
        if fields.array() != METADATA_MARKER {
            return None;
        }
        let [kind] = fields.array();
        Some((kind, fields.u32() as usize, fields.u32()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub number: u32,
    /// Samples per channel.
    pub samples: u32,
    payload_bytes: u32,
    payload_checksum: u32,
    /// Of the packed samples.
    pub audio_checksum: u32,
}

impl FrameHeader {
    pub const BYTES: usize = 28;

    pub fn new(number: u32, samples: u32, payload: &[u8], audio_checksum: u32) -> Self {
        Self {
            number,
            samples,
            payload_bytes: payload.len() as u32,
            payload_checksum: crc32fast::hash(payload),
            audio_checksum,
        }
    }

    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut out = Vec::with_capacity(Self::BYTES);
        out.extend(FRAME_MARKER);
        out.extend(self.number.to_le_bytes());
        out.extend(self.samples.to_le_bytes());
        out.extend(self.payload_bytes.to_le_bytes());
        out.extend(self.payload_checksum.to_le_bytes());
        out.extend(self.audio_checksum.to_le_bytes());
        with_checksum(out)
    }

    fn parse(bytes: &[u8], file: &FileHeader) -> Option<Self> {
        let mut fields = checked(bytes, Self::BYTES)?;
        if fields.array() != FRAME_MARKER {
            return None;
        }
        let header = Self {
            number: fields.u32(),
            samples: fields.u32(),
            payload_bytes: fields.u32(),
            payload_checksum: fields.u32(),
            audio_checksum: fields.u32(),
        };
        let max_bytes = max_frame_bytes(
            file.format.channels.into(),
            header.samples as usize,
            file.format.bits.into(),
        );
        let valid = (1..=file.frame_length).contains(&header.samples)
            && header.payload_bytes as usize <= max_bytes;
        valid.then_some(header)
    }

    /// The size of the header and the payload.
    pub fn total_bytes(&self) -> usize {
        Self::BYTES + self.payload_bytes as usize
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Footer {
    pub header: FileHeader,
    /// Samples per channel in the whole file.
    pub samples: u64,
    pub hash: [u8; 32],
    /// The size of each frame, including its header.
    pub frame_bytes: Vec<u32>,
}

impl Footer {
    /// Marker, file header, samples, hash and number of frames.
    const START_BYTES: usize = 4 + FileHeader::BYTES + 8 + 32 + 4;
    /// Checksum, length and end marker.
    const END_BYTES: usize = 4 + 4 + 4;

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.total_bytes());
        out.extend(FOOTER_MARKER);
        out.extend(self.header.to_bytes());
        out.extend(self.samples.to_le_bytes());
        out.extend(self.hash);
        out.extend((self.frame_bytes.len() as u32).to_le_bytes());
        for bytes in &self.frame_bytes {
            out.extend(bytes.to_le_bytes());
        }
        out.extend(crc32fast::hash(&out).to_le_bytes());
        out.extend(Self::tail(self.total_bytes()));
        out
    }

    /// The last bytes of a footer of this size, which its checksum does not cover.
    fn tail(size: usize) -> [u8; 8] {
        let mut tail = [0; 8];
        tail[..4].copy_from_slice(&(size as u32).to_le_bytes());
        tail[4..].copy_from_slice(&FOOTER_END);
        tail
    }

    fn total_bytes(&self) -> usize {
        Self::START_BYTES + 4 * self.frame_bytes.len() + Self::END_BYTES
    }

    /// The copy of the file header, if this seems to be a footer.
    fn file_header(bytes: &[u8]) -> Option<FileHeader> {
        FileHeader::parse(bytes.strip_prefix(&FOOTER_MARKER)?).ok()
    }

    /// The first fields of a footer and its size, if they are possible for this file.
    ///
    /// Checking this first avoids reading a lot of data for something that is not a footer.
    fn parse_start(bytes: &[u8], file: &FileHeader) -> Option<(Self, usize)> {
        let mut fields = Fields(bytes.get(..Self::START_BYTES)?);
        if fields.array() != FOOTER_MARKER {
            return None;
        }
        let header = FileHeader::parse(&fields.array::<{ FileHeader::BYTES }>()).ok()?;
        let footer = Self {
            header,
            samples: u64::from_le_bytes(fields.array()),
            hash: fields.array(),
            frame_bytes: Vec::new(),
        };
        let frames = fields.u32();
        let expected = footer.samples.div_ceil(file.frame_length.into());
        let size = 4 * u64::from(frames) + (Self::START_BYTES + Self::END_BYTES) as u64;
        let valid = header == *file && expected == u64::from(frames) && frames <= MAX_FRAMES;
        valid.then_some((footer, usize::try_from(size).ok()?))
    }

    /// `checksum` calculates the checksum of the bytes it gets.
    fn parse(bytes: &[u8], file: &FileHeader, checksum: impl FnOnce(&[u8]) -> u32) -> Option<Self> {
        let (mut footer, size) = Self::parse_start(bytes, file)?;
        let (covered, stored) = bytes.get(..size - 8)?.split_last_chunk()?;
        if checksum(covered) != u32::from_le_bytes(*stored) {
            return None;
        }
        let (frame_bytes, _) = covered[Self::START_BYTES..].as_chunks();
        footer.frame_bytes = frame_bytes.iter().map(|&b| u32::from_le_bytes(b)).collect();
        Some(footer)
    }
}

pub enum Item {
    Frame(FrameHeader, Vec<u8>),
    Footer {
        footer: Footer,
        /// Whether the bytes after the checksum are right.
        tail_is_intact: bool,
    },
    EndOfFile,
}

/// Where the frames of a file start.
pub struct Index {
    /// The first sample and the file offset of each frame, in ascending order.
    frames: Vec<(u64, u64)>,
    /// The offset after the last frame.
    end: u64,
    /// Samples per channel in the whole file.
    pub samples: u64,
    /// Of the audio. `None` if the footer is missing.
    pub hash: Option<[u8; 32]>,
}

impl Index {
    /// The offset from which a reader finds `sample`.
    pub fn offset(&self, sample: u64) -> u64 {
        if sample >= self.samples {
            return self.end;
        }
        let after = self.frames.partition_point(|&(first, _)| first <= sample);
        let frame = self.frames.get(after.saturating_sub(1));
        frame.map_or(self.end, |&(_, offset)| offset)
    }
}

/// Reads the parts of a file and skips over damage.
pub struct Source<R> {
    inner: R,
    /// Data that was read but not consumed starts at `start`.
    buffer: Vec<u8>,
    start: usize,
    /// The offset in the file of the first byte that was not consumed.
    pub offset: u64,
    checksums: RangeChecksums,
}

impl<R: Read> Source<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: Vec::new(),
            start: 0,
            offset: 0,
            checksums: RangeChecksums::default(),
        }
    }

    /// The next `count` bytes, or fewer at the end of the file.
    pub fn peek(&mut self, count: usize) -> io::Result<&[u8]> {
        let available = self.buffer.len() - self.start;
        if available < count {
            // At the end of a file this may happen for every byte, so it must not always move data.
            if self.start > self.buffer.len() / 2 {
                self.buffer.drain(..self.start);
                self.start = 0;
            }
            // This allocates only for data that exists, whatever a damaged length says.
            let missing = (count - available) as u64;
            self.inner
                .by_ref()
                .take(missing)
                .read_to_end(&mut self.buffer)?;
        }
        let rest = &self.buffer[self.start..];
        Ok(&rest[..count.min(rest.len())])
    }

    fn peek_with_checksums(&mut self, count: usize) -> io::Result<(&[u8], &mut RangeChecksums)> {
        self.peek(count)?;
        let rest = &self.buffer[self.start..];
        Ok((&rest[..count.min(rest.len())], &mut self.checksums))
    }

    pub fn consume(&mut self, count: usize) {
        self.start += count;
        self.offset += count as u64;
    }

    /// Reads the metadata and returns whether all of it was intact.
    pub fn read_metadata(
        &mut self,
        file: &FileHeader,
        blocks: &mut Vec<MetadataBlock>,
    ) -> io::Result<bool> {
        let mut intact = true;
        loop {
            let header = self.peek(MetadataBlock::HEADER_BYTES)?;
            let Some((kind, length, checksum)) = MetadataBlock::parse_header(header) else {
                intact = false;
                if self.is_at_audio(file)? || !self.find_marker()? {
                    return Ok(false);
                }
                continue;
            };
            self.consume(MetadataBlock::HEADER_BYTES);
            if kind == MetadataBlock::END {
                // Pictures can be much larger than anything that follows.
                self.buffer.drain(..self.start);
                self.start = 0;
                self.buffer.shrink_to(1 << 16);
                return Ok(intact);
            }
            let data = self.peek(length)?;
            let read = data.len();
            if read == length && crc32fast::hash(data) == checksum {
                let data = data.to_vec();
                blocks.push(MetadataBlock { kind, data });
            } else {
                intact = false;
            }
            self.consume(read);
        }
    }

    /// Whether a frame or the footer seems to start here.
    fn is_at_audio(&mut self, file: &FileHeader) -> io::Result<bool> {
        let is_frame = FrameHeader::parse(self.peek(FrameHeader::BYTES)?, file).is_some();
        Ok(is_frame || Footer::parse_start(self.peek(Footer::START_BYTES)?, file).is_some())
    }

    /// The next intact frame or footer.
    pub fn next_item(&mut self, file: &FileHeader) -> io::Result<Item> {
        loop {
            if let Some(header) = FrameHeader::parse(self.peek(FrameHeader::BYTES)?, file) {
                let total = header.total_bytes();
                let offset = self.offset;
                let (bytes, checksums) = self.peek_with_checksums(total)?;
                if bytes.len() == total
                    && checksums.of(bytes, offset, FrameHeader::BYTES) == header.payload_checksum
                {
                    let payload = bytes[FrameHeader::BYTES..].to_vec();
                    self.consume(total);
                    return Ok(Item::Frame(header, payload));
                }
            } else if let Some((_, size)) =
                Footer::parse_start(self.peek(Footer::START_BYTES)?, file)
            {
                let offset = self.offset;
                let (bytes, checksums) = self.peek_with_checksums(size)?;
                let footer = Footer::parse(bytes, file, |bytes| checksums.of(bytes, offset, 0));
                if let Some(footer) = footer {
                    let tail_is_intact = bytes[size - 8..] == Footer::tail(size);
                    self.consume(size);
                    return Ok(Item::Footer {
                        footer,
                        tail_is_intact,
                    });
                }
            }
            if !self.find_marker()? {
                return Ok(Item::EndOfFile);
            }
        }
    }

    /// Moves to the next possible marker after the current position.
    fn find_marker(&mut self) -> io::Result<bool> {
        const CHUNK: usize = 1 << 16;
        let skipped = self.peek(1)?.len();
        self.consume(skipped);
        loop {
            let chunk = self.peek(CHUNK)?;
            let length = chunk.len();
            if let Some(at) = chunk
                .windows(MARKER_PREFIX.len())
                .position(|window| window == MARKER_PREFIX)
            {
                self.consume(at);
                return Ok(true);
            }
            if length < CHUNK {
                self.consume(length);
                return Ok(false);
            }
            self.consume(length + 1 - MARKER_PREFIX.len());
        }
    }
}

impl<R: Read + Seek> Source<R> {
    pub fn seek(&mut self, offset: u64) -> io::Result<()> {
        self.inner.seek(SeekFrom::Start(offset))?;
        self.buffer.clear();
        self.checksums.clear();
        self.start = 0;
        self.offset = offset;
        Ok(())
    }

    /// Reads the copy of the file header in the footer, and moves to the metadata.
    pub fn read_backup_header(&mut self) -> Result<FileHeader, Error> {
        let header = match self.header_from_last_footer()? {
            Some(header) => header,
            None => self.header_from_any_footer()?.ok_or(Error::DamagedHeader)?,
        };
        self.seek(METADATA_START as u64)?;
        Ok(header)
    }

    fn header_from_last_footer(&mut self) -> io::Result<Option<FileHeader>> {
        let Some(size) = self.find_last_footer()? else {
            return Ok(None);
        };
        let Some(header) = Footer::file_header(self.peek(Footer::START_BYTES)?) else {
            return Ok(None);
        };
        let footer = self.read_last_footer(size, &header)?;
        Ok(footer.map(|footer| footer.header))
    }

    /// Searches the whole file, for a footer that is damaged at its end or has other data after it.
    fn header_from_any_footer(&mut self) -> io::Result<Option<FileHeader>> {
        self.seek(0)?;
        while self.find_marker()? {
            let Some(header) = Footer::file_header(self.peek(Footer::START_BYTES)?) else {
                continue;
            };
            let start = self.peek(Footer::START_BYTES)?;
            let Some((_, size)) = Footer::parse_start(start, &header) else {
                continue;
            };
            let offset = self.offset;
            let (bytes, checksums) = self.peek_with_checksums(size)?;
            if Footer::parse(bytes, &header, |bytes| checksums.of(bytes, offset, 0)).is_some() {
                return Ok(Some(header));
            }
        }
        Ok(None)
    }

    /// Reads the index from the footer, or rebuilds it from the frames if that is not possible.
    ///
    /// The frames are expected from `audio_start`. This moves the source to an arbitrary position.
    pub fn read_index(&mut self, file: &FileHeader, audio_start: u64) -> io::Result<Index> {
        if let Some(index) = self.index_from_footer(file)? {
            return Ok(index);
        }
        self.seek(audio_start)?;
        let mut index = Index {
            frames: Vec::new(),
            end: audio_start,
            samples: 0,
            hash: None,
        };
        loop {
            match self.next_item(file)? {
                Item::Frame(header, _) => {
                    let first = u64::from(header.number) * u64::from(file.frame_length);
                    let end = first + u64::from(header.samples);
                    // Only a repeated or misplaced frame can start before the end of another.
                    if first >= index.samples {
                        let offset = self.offset - header.total_bytes() as u64;
                        index.frames.push((first, offset));
                        index.samples = end;
                        index.end = self.offset;
                    }
                }
                Item::Footer { footer, .. } => {
                    index.samples = index.samples.max(footer.samples);
                    index.hash = Some(footer.hash);
                    return Ok(index);
                }
                Item::EndOfFile => return Ok(index),
            }
        }
    }

    /// Moves to the footer and returns its size, if the file ends with one. It may be invalid.
    fn find_last_footer(&mut self) -> io::Result<Option<u32>> {
        const TAIL: usize = 8;
        let length = self.inner.seek(SeekFrom::End(0))?;
        let Some(tail) = length.checked_sub(TAIL as u64) else {
            return Ok(None);
        };
        self.seek(tail)?;
        let tail = self.peek(TAIL)?;
        if tail.len() < TAIL {
            return Ok(None);
        }
        let mut fields = Fields(tail);
        let size = fields.u32();
        if fields.array() != FOOTER_END {
            return Ok(None);
        }
        let Some(start) = length.checked_sub(size.into()) else {
            return Ok(None);
        };
        self.seek(start)?;
        Ok(Some(size))
    }

    /// Parses the footer at the current position, which has to end where the file does.
    fn read_last_footer(&mut self, size: u32, file: &FileHeader) -> io::Result<Option<Footer>> {
        let start = Footer::parse_start(self.peek(Footer::START_BYTES)?, file);
        if start.is_none_or(|(_, expected)| expected as u64 != u64::from(size)) {
            return Ok(None);
        }
        let bytes = self.peek(size as usize)?;
        Ok(Footer::parse(bytes, file, crc32fast::hash))
    }

    fn index_from_footer(&mut self, file: &FileHeader) -> io::Result<Option<Index>> {
        let Some(size) = self.find_last_footer()? else {
            return Ok(None);
        };
        let end = self.offset;
        let Some(footer) = self.read_last_footer(size, file)? else {
            return Ok(None);
        };

        let audio_bytes = footer.frame_bytes.iter().map(|&b| u64::from(b)).sum();
        let Some(mut offset) = end.checked_sub(audio_bytes) else {
            return Ok(None);
        };
        // The offsets are wrong if bytes were added or removed between the frames.
        self.seek(offset)?;
        let first = FrameHeader::parse(self.peek(FrameHeader::BYTES)?, file);
        if !footer.frame_bytes.is_empty() && first.is_none_or(|header| header.number != 0) {
            return Ok(None);
        }
        let mut frames = Vec::with_capacity(footer.frame_bytes.len());
        for (number, bytes) in (0_u64..).zip(footer.frame_bytes) {
            frames.push((number * u64::from(file.frame_length), offset));
            offset += u64::from(bytes);
        }
        Ok(Some(Index {
            frames,
            end,
            samples: footer.samples,
            hash: Some(footer.hash),
        }))
    }
}

fn with_checksum<const N: usize>(mut fields: Vec<u8>) -> [u8; N] {
    fields.extend(crc32fast::hash(&fields).to_le_bytes());
    fields.try_into().expect("the size of a header is fixed")
}

/// The fields in the first `size` bytes, if the checksum at the end of them is right.
fn checked(bytes: &[u8], size: usize) -> Option<Fields<'_>> {
    let (fields, checksum) = bytes.get(..size)?.split_last_chunk()?;
    (crc32fast::hash(fields) == u32::from_le_bytes(*checksum)).then_some(Fields(fields))
}

/// Reads fixed-size fields. The caller checks the total size first.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn skip(&mut self, count: usize) {
        self.0 = &self.0[count..];
    }

    fn array<const N: usize>(&mut self) -> [u8; N] {
        let (array, rest) = self.0.split_first_chunk().expect("the size was checked");
        self.0 = rest;
        *array
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.array())
    }
}
