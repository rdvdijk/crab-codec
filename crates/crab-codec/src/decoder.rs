use crate::buffers::Buffers;
use crate::container::{
    FileHeader, Footer, FrameHeader, Index, Item, METADATA_START, MetadataBlock, Source,
};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::{decode_frame, describe_frame};
use crate::frame_info::FrameInfo;
use crate::packed::Packing;
use crate::pool::{OrderedResults, ThreadPool};
use std::fmt;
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
    /// Where the source must continue, if it is somewhere else because a call failed.
    resume_at: Option<u64>,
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
    after_damage: Option<DecodedFrame>,
    /// Whether [`Error::DamagedEnd`] must still be reported.
    end_is_damaged: bool,
    /// Whether `parts` contains the last part of the file.
    input_ended: bool,
    finished: bool,
}

enum Part {
    /// `None` if the frame is invalid.
    Frame(Option<DecodedFrame>),
    Footer {
        footer: Footer,
        tail_is_intact: bool,
    },
    EndOfFile,
    ReadError(io::Error),
}

struct DecodedFrame {
    /// The position in the file of the first sample, counted per channel.
    position: u64,
    /// Packed samples.
    data: Vec<u8>,
}

impl<R> fmt::Debug for Decoder<R> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("format", &self.header.format)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl<R: Read> Decoder<R> {
    /// Reads the start of a file, up to the audio.
    ///
    /// The input is read in large pieces, so it does not need a buffer.
    ///
    /// # Errors
    ///
    /// If reading fails, or if this is not a CRAB file, has another format version, or is damaged at
    /// the start. Damaged metadata is not an error, see [`Decoder::metadata_is_intact`].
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
        let header = FileHeader::parse_start(source.peek(METADATA_START)?)?;
        source.consume(METADATA_START);
        Self::after_header(source, header, pool)
    }

    fn after_header(
        mut source: Source<R>,
        header: FileHeader,
        pool: Option<ThreadPool>,
    ) -> Result<Self, Error> {
        let mut metadata = Vec::new();
        let metadata_is_intact = source.read_metadata(&header, &mut metadata)?;
        Ok(Self {
            audio_start: source.offset,
            source,
            header,
            metadata,
            metadata_is_intact,
            index: None,
            resume_at: None,
            position: 0,
            parts: OrderedResults::new(pool),
            buffers: Buffers::default(),
            parts_end: 0,
            repeated: None,
            hasher: Some(AudioHasher::default()),
            after_damage: None,
            end_is_damaged: false,
            input_ended: false,
            finished: false,
        })
    }

    /// The properties of the audio.
    pub fn format(&self) -> AudioFormat {
        self.header.format
    }

    /// Everything that was stored with the audio, including padding.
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
    ///
    /// If bytes are missing there, reading can also miss the start of the audio. [`Decoder::seek`] to
    /// the start finds it.
    pub fn metadata_is_intact(&self) -> bool {
        self.metadata_is_intact
    }

    /// Decodes the next piece of audio, or returns `None` at the end.
    ///
    /// After [`Error::DamagedAudio`], the next call continues with the audio after the damage. If
    /// all audio was read from the start, the last call compares it with the hash in the file.
    ///
    /// # Errors
    ///
    /// If reading fails, which can be tried again, or if a part of the file is damaged or missing.
    pub fn read(&mut self) -> Result<Option<Block>, Error> {
        if self.resume_at.is_some() {
            let error = "the position is unknown after an earlier error, and a new seek is needed";
            return Err(io::Error::other(error).into());
        }
        if let Some(frame) = self.after_damage.take() {
            return Ok(Some(self.accept(frame)));
        }
        while !self.finished {
            self.read_ahead();
            match self.parts.next() {
                Some(Part::Frame(frame)) => {
                    let Some(frame) = frame.and_then(|frame| self.unread_part(frame)) else {
                        continue;
                    };
                    if frame.position > self.position {
                        let damage = self.skip_to(frame.position);
                        self.after_damage = Some(frame);
                        return Err(damage);
                    }
                    return Ok(Some(self.accept(frame)));
                }
                Some(Part::Footer {
                    footer,
                    tail_is_intact,
                }) => {
                    self.finished = true;
                    self.end_is_damaged = !tail_is_intact;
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
        if std::mem::take(&mut self.end_is_damaged) {
            return Err(Error::DamagedEnd);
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
                        let packing = Packing::new(&self.header.format);
                        let samples = header.samples as usize;
                        let buffers = self.buffers.clone();
                        self.parts.add(samples * packing.channels, move || {
                            let mut data = buffers.take(samples * packing.moment_bytes());
                            let decoded = decode_frame(&payload, &mut data, packing, samples);
                            // Changed frames would otherwise hide their audio from the fuzzer.
                            let valid = decoded.is_some()
                                && (cfg!(fuzzing)
                                    || crc32fast::hash(&data) == header.audio_checksum);
                            Part::Frame(valid.then_some(DecodedFrame {
                                position: first,
                                data,
                            }))
                        });
                    }
                    continue;
                }
                Ok(Item::Footer {
                    footer,
                    tail_is_intact,
                }) => Part::Footer {
                    footer,
                    tail_is_intact,
                },
                Ok(Item::EndOfFile) => Part::EndOfFile,
                Err(error) => Part::ReadError(error),
            };
            self.parts.add_ready(part);
            self.input_ended = true;
        }
    }

    /// The part of a frame from the current position, if there is any.
    fn unread_part(&self, mut frame: DecodedFrame) -> Option<DecodedFrame> {
        let read = self.position.saturating_sub(frame.position);
        let bytes = usize::try_from(read)
            .ok()?
            .checked_mul(Packing::new(&self.header.format).moment_bytes())?;
        if bytes >= frame.data.len() {
            return None;
        }
        frame.data.drain(..bytes);
        frame.position += read;
        Some(frame)
    }

    fn accept(&mut self, frame: DecodedFrame) -> Block {
        let DecodedFrame { position, data } = frame;
        if let Some(hasher) = &mut self.hasher {
            hasher.update(&data);
        }
        let packing = Packing::new(&self.header.format);
        self.position = position + (data.len() / packing.moment_bytes()) as u64;
        let samples = packing.unpack(&data).collect();
        self.buffers.give_back(data);
        Block { position, samples }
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
    ///
    /// # Errors
    ///
    /// If reading fails, or if the copy is damaged as well.
    pub fn recover(input: R) -> Result<Self, Error> {
        Self::open_damaged(input, None)
    }

    /// Like [`Decoder::recover`], but decodes on the threads of a pool.
    pub fn recover_with_pool(input: R, pool: ThreadPool) -> Result<Self, Error> {
        Self::open_damaged(input, Some(pool))
    }

    fn open_damaged(input: R, pool: Option<ThreadPool>) -> Result<Self, Error> {
        let mut source = Source::new(input);
        let header = source.read_backup_header()?;
        Self::after_header(source, header, pool)
    }

    /// The number of samples per channel.
    ///
    /// If the end of the file is damaged, this reads the whole file and counts what is left.
    ///
    /// # Errors
    ///
    /// Only if reading fails.
    pub fn total_samples(&mut self) -> Result<u64, Error> {
        Ok(self.load_index()?.samples)
    }

    /// The BLAKE3 hash of the audio that was encoded, or `None` if the end of the file is damaged.
    ///
    /// It covers interleaved little-endian signed integers of whole bytes.
    ///
    /// # Errors
    ///
    /// Only if reading fails.
    pub fn audio_hash(&mut self) -> Result<Option<[u8; 32]>, Error> {
        Ok(self.load_index()?.hash)
    }

    /// Describes all intact frames, without decoding them.
    ///
    /// This reads the whole file, and does not change where [`Decoder::read`] continues. Frames only
    /// leave out audio if they are damaged or missing.
    ///
    /// # Errors
    ///
    /// Only if reading fails.
    pub fn frames(&mut self) -> Result<Vec<FrameInfo>, Error> {
        self.resume()?;
        self.resume_at = Some(self.source.offset);
        let frames = self.read_frames();
        self.resume()?;
        Ok(frames?)
    }

    fn read_frames(&mut self) -> io::Result<Vec<FrameInfo>> {
        self.source.seek(self.audio_start)?;
        let packing = Packing::new(&self.header.format);
        let mut frames = Vec::new();
        let mut end = 0;
        while let Item::Frame(header, payload) = self.source.next_item(&self.header)? {
            let first = u64::from(header.number) * u64::from(self.header.frame_length);
            // Only a repeated or misplaced frame can start before the end of another.
            if first >= end
                && let Some(frame) = describe_frame(&payload, packing, first, header.samples)
            {
                end = first + u64::from(header.samples);
                frames.push(frame);
            }
        }
        Ok(frames)
    }

    /// Continues reading at exactly this sample, counted per channel, or at the end if there are
    /// fewer.
    ///
    /// # Errors
    ///
    /// Only if reading fails. Until another call succeeds, the position is then unknown.
    pub fn seek(&mut self, sample: u64) -> Result<(), Error> {
        let index = self.load_index()?;
        let position = sample.min(index.samples);
        self.resume_at = Some(index.offset(position));
        self.position = position;
        self.hasher = (position == 0).then(AudioHasher::default);
        self.parts.clear();
        self.parts_end = position;
        self.repeated = None;
        self.after_damage = None;
        self.end_is_damaged = false;
        self.input_ended = false;
        self.finished = false;
        self.resume()?;
        Ok(())
    }

    /// Does not change where the source continues.
    fn load_index(&mut self) -> Result<&Index, Error> {
        self.resume()?;
        let index = match self.index.take() {
            Some(index) => index,
            None => {
                self.resume_at = Some(self.source.offset);
                let index = self.source.read_index(&self.header, self.audio_start);
                self.resume()?;
                index?
            }
        };
        Ok(self.index.insert(index))
    }

    fn resume(&mut self) -> io::Result<()> {
        if let Some(offset) = self.resume_at {
            self.source.seek(offset)?;
            self.resume_at = None;
        }
        Ok(())
    }
}
