//! The parts of a `.crab` file around the encoded audio.
//!
//! ```text
//! file header | metadata blocks | end of metadata | frames | footer
//! ```
//!
//! Every part has its own checksum. Frames start with a marker, so that a reader can find the next
//! one after damage. The footer repeats the file header, because nothing can be decoded without it.
//! All integers are little-endian.

use crate::error::Error;
use crate::format::AudioFormat;
use crate::frame::max_frame_bytes;
use std::io::{self, Read, Seek, SeekFrom};

const MAGIC: [u8; 4] = *b"CRAB";
const VERSION: u8 = 1;
const INTEGER_SAMPLES: u8 = 0;

/// Both markers start with the same bytes, so that one search finds either.
const MARKER_PREFIX: [u8; 3] = [0xCB, 0xA7, 0x5D];
const FRAME_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'F'];
const FOOTER_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'E'];
const FOOTER_END: [u8; 4] = *b"BARC";

/// Bounds the memory that a decoder needs. It is enough for 5 seconds at 768 kHz.
pub const MAX_FRAME_LENGTH: u32 = 1 << 22;
/// Keeps the size of the footer below 2^32 bytes.
pub const MAX_FRAMES: u32 = 1 << 29;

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

    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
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
    pub(crate) const HEADER_BYTES: usize = 13;
    const END: u8 = 0;

    /// Room for this many bytes of later changes. See [`update_metadata`](crate::update_metadata).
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
        let length = u32::try_from(data.len())
            .map_err(|_| Error::InvalidInput("a metadata block is too large"))?;
        let mut out = vec![kind];
        out.extend(length.to_le_bytes());
        out.extend(crc32fast::hash(data).to_le_bytes());
        Ok(with_checksum(out))
    }

    fn end() -> [u8; Self::HEADER_BYTES] {
        with_checksum(vec![Self::END, 0, 0, 0, 0, 0, 0, 0, 0])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub number: u32,
    /// Samples per channel.
    pub samples: u32,
    payload_bytes: u32,
    payload_checksum: u32,
}

impl FrameHeader {
    pub const BYTES: usize = 24;

    pub fn new(number: u32, samples: u32, payload: &[u8]) -> Self {
        Self {
            number,
            samples,
            payload_bytes: payload.len() as u32,
            payload_checksum: crc32fast::hash(payload),
        }
    }

    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut out = Vec::with_capacity(Self::BYTES);
        out.extend(FRAME_MARKER);
        out.extend(self.number.to_le_bytes());
        out.extend(self.samples.to_le_bytes());
        out.extend(self.payload_bytes.to_le_bytes());
        out.extend(self.payload_checksum.to_le_bytes());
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

    fn total_bytes(&self) -> usize {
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
        out.extend((self.total_bytes() as u32).to_le_bytes());
        out.extend(FOOTER_END);
        out
    }

    fn total_bytes(&self) -> usize {
        Self::START_BYTES + 4 * self.frame_bytes.len() + Self::END_BYTES
    }

    /// The size of a footer, given at least its first bytes.
    fn size(bytes: &[u8]) -> Option<usize> {
        if bytes.get(..4)? != FOOTER_MARKER {
            return None;
        }
        let frames = Fields(bytes.get(Self::START_BYTES - 4..Self::START_BYTES)?).u32();
        (frames as usize)
            .checked_mul(4)?
            .checked_add(Self::START_BYTES + Self::END_BYTES)
    }

    fn parse(bytes: &[u8], file: &FileHeader) -> Option<Self> {
        let size = Self::size(bytes)?;
        let mut fields = checked(bytes, size - 8)?;
        fields.skip(4);
        let header = FileHeader::parse(&fields.array::<{ FileHeader::BYTES }>()).ok()?;
        let samples = u64::from_le_bytes(fields.array());
        let hash = fields.array();
        let frames = fields.u32();
        let footer = Self {
            header,
            samples,
            hash,
            frame_bytes: (0..frames).map(|_| fields.u32()).collect(),
        };
        let expected = samples.div_ceil(file.frame_length.into());
        (header == *file && expected == u64::from(frames)).then_some(footer)
    }
}

pub enum Item {
    Frame(FrameHeader, Vec<u8>),
    Footer(Footer),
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
}

impl<R: Read> Source<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buffer: Vec::new(),
            start: 0,
            offset: 0,
        }
    }

    /// The next `count` bytes, or fewer at the end of the file.
    pub fn peek(&mut self, count: usize) -> io::Result<&[u8]> {
        let available = self.buffer.len() - self.start;
        if available < count {
            self.buffer.drain(..self.start);
            self.start = 0;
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

    pub fn consume(&mut self, count: usize) {
        self.start += count;
        self.offset += count as u64;
    }

    /// Reads the metadata and returns whether all of it was intact.
    pub fn read_metadata(&mut self, blocks: &mut Vec<MetadataBlock>) -> io::Result<bool> {
        let mut intact = true;
        loop {
            let header = self.peek(MetadataBlock::HEADER_BYTES)?;
            let Some(mut fields) = checked(header, MetadataBlock::HEADER_BYTES) else {
                return Ok(false);
            };
            let [kind] = fields.array();
            let length = fields.u32() as usize;
            let checksum = fields.u32();
            self.consume(MetadataBlock::HEADER_BYTES);
            if kind == MetadataBlock::END {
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

    /// The next intact frame or footer.
    pub fn next_item(&mut self, file: &FileHeader) -> io::Result<Item> {
        loop {
            if let Some(header) = FrameHeader::parse(self.peek(FrameHeader::BYTES)?, file) {
                let total = header.total_bytes();
                let bytes = self.peek(total)?;
                if let Some(payload) = bytes.get(FrameHeader::BYTES..total)
                    && crc32fast::hash(payload) == header.payload_checksum
                {
                    let payload = payload.to_vec();
                    self.consume(total);
                    return Ok(Item::Frame(header, payload));
                }
            } else if let Some(size) = Footer::size(self.peek(Footer::START_BYTES)?)
                && let Some(footer) = Footer::parse(self.peek(size)?, file)
            {
                self.consume(size);
                return Ok(Item::Footer(footer));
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
        self.start = 0;
        self.offset = offset;
        Ok(())
    }

    /// Reads the copy of the file header at the end of the file, and moves to the metadata.
    pub fn read_backup_header(&mut self) -> Result<FileHeader, Error> {
        let bytes = self.last_footer()?.ok_or(Error::DamagedHeader)?;
        let header = bytes.get(4..).ok_or(Error::DamagedHeader)?;
        let header = FileHeader::parse(header)?;
        Footer::parse(&bytes, &header).ok_or(Error::DamagedHeader)?;
        self.seek(FileHeader::BYTES as u64)?;
        Ok(header)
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
                Item::Footer(footer) => {
                    index.samples = index.samples.max(footer.samples);
                    index.hash = Some(footer.hash);
                    return Ok(index);
                }
                Item::EndOfFile => return Ok(index),
            }
        }
    }

    /// The bytes of the footer, if the file ends with one. They may still be invalid.
    fn last_footer(&mut self) -> io::Result<Option<Vec<u8>>> {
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
        Ok(Some(self.peek(size as usize)?.to_vec()))
    }

    fn index_from_footer(&mut self, file: &FileHeader) -> io::Result<Option<Index>> {
        let Some(bytes) = self.last_footer()? else {
            return Ok(None);
        };
        let end = self.offset;
        let Some(footer) = Footer::parse(&bytes, file) else {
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
