use crate::buffers::Buffers;
use crate::container::{FileHeader, Footer, FrameHeader, Index, Item, MetadataBlock, Source};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::decode_frame;
use crate::least_squares::PADDING;
use crate::pool::{OrderedResults, ThreadPool};
use std::io::{self, Read, Seek};

/// A piece of decoded audio.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Block {
    /// The position in the file of the first sample, counted per channel.
    pub position: u64,
    /// Interleaved samples.
    pub samples: Vec<i32>,
}

/// Reads a `.crab` file.
///
/// Damaged and malicious files give errors, never a panic. Memory use is limited: besides the
/// metadata, a decoder holds at most about 1 GiB of audio, and far less for ordinary files. Silence
/// takes almost no space, so a small file can still contain days of audio. Programs that decode
/// files from strangers should decide for themselves when to stop.
pub struct Decoder<R> {
    source: Source<R>,
    header: FileHeader,
    metadata: Vec<MetadataBlock>,
    metadata_is_intact: bool,
    audio_start: u64,
    index: Option<Index>,
    /// The next sample to return, counted per channel.
    position: u64,
    /// Parts of the file after `position` that were already read.
    parts: OrderedResults<Part>,
    buffers: Buffers,
    /// The end of the last sample in `parts`, or in audio that was already returned.
    parts_end: u64,
    /// A frame that `parts` seems to contain already.
    repeated: Option<(FrameHeader, Vec<u8>)>,
    /// `None` if some audio was skipped, because the hash covers all of it.
    hasher: Option<AudioHasher>,
    /// A block that follows damage, which was reported first.
    after_damage: Option<Block>,
    /// Whether `parts` contains the last part of the file.
    input_ended: bool,
    finished: bool,
}

enum Part {
    /// `None` if the frame is invalid.
    Frame(Option<DecodedFrame>),
    Footer(Footer),
    EndOfFile,
    ReadError(io::Error),
}

struct DecodedFrame {
    /// The position in the file of the first sample, counted per channel.
    position: u64,
    /// In the form that [`decode_frame`] gives.
    channels: Vec<Vec<i32>>,
}

impl<R: Read> Decoder<R> {
    /// Reads the start of a file, up to the audio.
    ///
    /// The input is read in large pieces, so it does not need a buffer.
    pub fn new(input: R) -> Result<Self, Error> {
        Self::open(input, None)
    }

    /// Like [`Decoder::new`], but decodes on the threads of a pool.
    ///
    /// The decoder then reads ahead in the input, by up to one and a half frames for each thread.
    pub fn with_pool(input: R, pool: ThreadPool) -> Result<Self, Error> {
        Self::open(input, Some(pool))
    }

    fn open(input: R, pool: Option<ThreadPool>) -> Result<Self, Error> {
        let mut source = Source::new(input);
        let header = FileHeader::parse(source.peek(FileHeader::BYTES)?)?;
        source.consume(FileHeader::BYTES);
        Self::after_header(source, header, pool)
    }

    fn after_header(
        mut source: Source<R>,
        header: FileHeader,
        pool: Option<ThreadPool>,
    ) -> Result<Self, Error> {
        let mut metadata = Vec::new();
        let metadata_is_intact = source.read_metadata(&mut metadata)?;
        Ok(Self {
            audio_start: source.offset,
            source,
            header,
            metadata,
            metadata_is_intact,
            index: None,
            position: 0,
            parts: OrderedResults::new(pool),
            buffers: Buffers::default(),
            parts_end: 0,
            repeated: None,
            hasher: Some(AudioHasher::new(&header.format)),
            after_damage: None,
            input_ended: false,
            finished: false,
        })
    }

    pub fn format(&self) -> AudioFormat {
        self.header.format
    }

    pub fn metadata(&self) -> &[MetadataBlock] {
        &self.metadata
    }

    /// The first block of a kind.
    pub fn metadata_block(&self, kind: u8) -> Option<&MetadataBlock> {
        self.metadata.iter().find(|block| block.kind == kind)
    }

    /// Where the audio starts in the file.
    pub(crate) fn audio_start(&self) -> u64 {
        self.audio_start
    }

    /// Whether [`Decoder::metadata`] is complete. Damaged blocks are left out.
    pub fn metadata_is_intact(&self) -> bool {
        self.metadata_is_intact
    }

    /// Decodes the next piece of audio, or returns `None` at the end.
    ///
    /// After [`Error::DamagedAudio`], the next call continues with the audio after the damage. If
    /// all audio was read from the start, the last call compares it with the hash in the file.
    pub fn read(&mut self) -> Result<Option<Block>, Error> {
        if let Some(block) = self.after_damage.take() {
            return Ok(Some(self.accept(block)));
        }
        while !self.finished {
            self.read_ahead();
            match self.parts.next() {
                Some(Part::Frame(frame)) => {
                    let block = frame.map(|frame| self.interleave(frame));
                    let Some(block) = block.and_then(|block| self.unread_part(block)) else {
                        continue;
                    };
                    if block.position > self.position {
                        let damage = self.skip_to(block.position);
                        self.after_damage = Some(block);
                        return Err(damage);
                    }
                    return Ok(Some(self.accept(block)));
                }
                Some(Part::Footer(footer)) => {
                    self.finished = true;
                    if footer.samples > self.position {
                        return Err(self.skip_to(footer.samples));
                    }
                    if let Some(hasher) = &self.hasher
                        && hasher.finish() != footer.hash
                    {
                        return Err(Error::HashMismatch);
                    }
                }
                Some(Part::EndOfFile) | None => {
                    self.finished = true;
                    return Err(Error::Incomplete);
                }
                Some(Part::ReadError(error)) => {
                    self.input_ended = false;
                    return Err(error.into());
                }
            }
        }
        Ok(None)
    }

    /// Starts decoding frames until enough of them are waiting.
    fn read_ahead(&mut self) {
        while !self.input_ended && !self.parts.is_full() {
            let item = match self.repeated.take() {
                Some((header, payload)) => Ok(Item::Frame(header, payload)),
                None => self.source.next_item(&self.header),
            };
            let part = match item {
                Ok(Item::Frame(header, payload)) => {
                    let first = u64::from(header.number) * u64::from(self.header.frame_length);
                    let end = first + u64::from(header.samples);
                    // It is only needed if the earlier frame turns out to be invalid. Decoding it
                    // anyway could take very long in a file with many repeated frames.
                    if end <= self.parts_end && !self.parts.is_empty() {
                        self.repeated = Some((header, payload));
                        return;
                    }
                    if end > self.position {
                        self.parts_end = self.parts_end.max(end);
                        let format = self.header.format;
                        let samples = header.samples as usize;
                        let buffers = self.buffers.clone();
                        let total = samples * usize::from(format.channels);
                        self.parts.add(total, move || {
                            let mut channels: Vec<_> = (0..format.channels)
                                .map(|_| buffers.take(PADDING + samples))
                                .collect();
                            let bits = format.bits.into();
                            let valid = decode_frame(&payload, &mut channels, samples, bits);
                            Part::Frame(valid.map(|()| DecodedFrame {
                                position: first,
                                channels,
                            }))
                        });
                    }
                    continue;
                }
                Ok(Item::Footer(footer)) => Part::Footer(footer),
                Ok(Item::EndOfFile) => Part::EndOfFile,
                Err(error) => Part::ReadError(error),
            };
            self.parts.add_ready(part);
            self.input_ended = true;
        }
    }

    fn interleave(&self, frame: DecodedFrame) -> Block {
        // Small enough for the processor's cache, which makes this much faster for many channels.
        const PIECE: usize = 1024;
        let count = frame.channels.len();
        let mut samples = vec![0; count * (frame.channels[0].len() - PADDING)];
        for (at, piece) in samples.chunks_mut(count * PIECE).enumerate() {
            for (i, channel) in frame.channels.iter().enumerate() {
                let outputs = piece[i..].iter_mut().step_by(count);
                for (output, sample) in outputs.zip(&channel[PADDING + at * PIECE..]) {
                    *output = *sample;
                }
            }
        }
        self.buffers.give_back(frame.channels);
        Block {
            position: frame.position,
            samples,
        }
    }

    /// The part of a block from the current position, if there is any.
    fn unread_part(&self, mut block: Block) -> Option<Block> {
        let read = self.position.saturating_sub(block.position);
        let values = usize::try_from(read)
            .ok()?
            .checked_mul(self.header.format.channels.into())?;
        if values >= block.samples.len() {
            return None;
        }
        block.samples.drain(..values);
        block.position += read;
        Some(block)
    }

    fn accept(&mut self, block: Block) -> Block {
        if let Some(hasher) = &mut self.hasher {
            hasher.update(&block.samples);
        }
        let samples = block.samples.len() / usize::from(self.header.format.channels);
        self.position = block.position + samples as u64;
        block
    }

    fn skip_to(&mut self, position: u64) -> Error {
        self.hasher = None;
        let start = std::mem::replace(&mut self.position, position);
        Error::DamagedAudio {
            start,
            end: position,
        }
    }
}

/// These need the whole file, starting at position 0 of the input.
impl<R: Read + Seek> Decoder<R> {
    /// Opens a file whose header is damaged, with the copy of the header at the end of the file.
    pub fn recover(input: R) -> Result<Self, Error> {
        let mut source = Source::new(input);
        let header = source.read_backup_header()?;
        Self::after_header(source, header, None)
    }

    /// The number of samples per channel.
    ///
    /// If the end of the file is damaged, this reads the whole file and counts what is left.
    pub fn total_samples(&mut self) -> Result<u64, Error> {
        let offset = self.source.offset;
        let samples = self.load_index()?.samples;
        self.source.seek(offset)?;
        Ok(samples)
    }

    /// The BLAKE3 hash of the audio that was encoded, or `None` if the end of the file is damaged.
    ///
    /// It covers interleaved little-endian signed integers of whole bytes.
    pub fn audio_hash(&mut self) -> Result<Option<[u8; 32]>, Error> {
        let offset = self.source.offset;
        let hash = self.load_index()?.hash;
        self.source.seek(offset)?;
        Ok(hash)
    }

    /// Continues reading at exactly this sample, counted per channel, or at the end if there are
    /// fewer.
    pub fn seek(&mut self, sample: u64) -> Result<(), Error> {
        let index = self.load_index()?;
        let position = sample.min(index.samples);
        let offset = index.offset(position);
        self.source.seek(offset)?;
        self.position = position;
        self.hasher = (position == 0).then(|| AudioHasher::new(&self.header.format));
        self.parts.clear();
        self.parts_end = position;
        self.repeated = None;
        self.after_damage = None;
        self.input_ended = false;
        self.finished = false;
        Ok(())
    }

    fn load_index(&mut self) -> Result<&Index, Error> {
        let index = match self.index.take() {
            Some(index) => index,
            None => self.source.read_index(&self.header, self.audio_start)?,
        };
        Ok(self.index.insert(index))
    }
}
