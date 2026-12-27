use crate::container::{FileHeader, FrameHeader, Index, Item, MetadataBlock, Source};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::decode_frame;
use std::io::{Read, Seek};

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
pub struct Decoder<R> {
    source: Source<R>,
    header: FileHeader,
    metadata: Vec<MetadataBlock>,
    metadata_is_intact: bool,
    audio_start: u64,
    index: Option<Index>,
    /// The next sample to return, counted per channel.
    position: u64,
    /// `None` if some audio was skipped, because the hash covers all of it.
    hasher: Option<AudioHasher>,
    /// A block that follows damage, which was reported first.
    after_damage: Option<Block>,
    finished: bool,
}

impl<R: Read> Decoder<R> {
    /// Reads the start of a file, up to the audio.
    ///
    /// The input is read in large pieces, so it does not need a buffer.
    pub fn new(input: R) -> Result<Self, Error> {
        let mut source = Source::new(input);
        let header = FileHeader::parse(source.peek(FileHeader::BYTES)?)?;
        source.consume(FileHeader::BYTES);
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
            hasher: Some(AudioHasher::new(&header.format)),
            after_damage: None,
            finished: false,
        })
    }

    pub fn format(&self) -> AudioFormat {
        self.header.format
    }

    pub fn metadata(&self) -> &[MetadataBlock] {
        &self.metadata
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
            match self.source.next_item(&self.header)? {
                Item::Frame(header, payload) => {
                    let Some(block) = self.decode(&header, &payload) else {
                        continue;
                    };
                    if block.position > self.position {
                        let damage = self.skip_to(block.position);
                        self.after_damage = Some(block);
                        return Err(damage);
                    }
                    return Ok(Some(self.accept(block)));
                }
                Item::Footer(footer) => {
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
                Item::EndOfFile => {
                    self.finished = true;
                    return Err(Error::Incomplete);
                }
            }
        }
        Ok(None)
    }

    /// Decodes the part of a frame from the current position, if there is any.
    fn decode(&self, header: &FrameHeader, payload: &[u8]) -> Option<Block> {
        let first = u64::from(header.number) * u64::from(self.header.frame_length);
        let skipped = self.position.saturating_sub(first);
        if skipped >= header.samples.into() {
            return None;
        }
        let format = &self.header.format;
        let channels = decode_frame(
            payload,
            format.channels.into(),
            header.samples as usize,
            format.bits.into(),
        )?;
        let mut samples = Vec::with_capacity(channels.len() * channels[0].len());
        for at in skipped as usize..channels[0].len() {
            samples.extend(channels.iter().map(|channel| channel[at]));
        }
        Some(Block {
            position: first + skipped,
            samples,
        })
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
    /// The number of samples per channel.
    ///
    /// If the end of the file is damaged, this reads the whole file and counts what is left.
    pub fn total_samples(&mut self) -> Result<u64, Error> {
        let offset = self.source.offset;
        let samples = self.load_index()?.samples;
        self.source.seek(offset)?;
        Ok(samples)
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
        self.after_damage = None;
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
