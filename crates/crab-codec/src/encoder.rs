use crate::buffers::Buffers;
use crate::container::{
    FileHeader, Footer, FrameHeader, MAX_FRAME_LENGTH, MAX_FRAMES, MetadataBlock,
};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::{encode_frame, sample_range};
use crate::packed::Packing;
use crate::pool::{OrderedResults, ThreadPool};
use crate::settings::Settings;
use std::io::Write;
use std::sync::Arc;

/// Keeps very low sample rates from spending most of the file on frame headers.
const MIN_DEFAULT_FRAME_LENGTH: u32 = 1 << 14;

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EncoderOptions {
    pub settings: Settings,
    /// Samples per channel in each frame. If this is `None`, about 4 seconds for settings with a filter
    /// of 1,024 taps or more, and 2 seconds for others.
    pub frame_length: Option<u32>,
    pub metadata: Vec<MetadataBlock>,
    /// Encodes on these threads instead of the calling one. The memory in use grows with their number.
    pub pool: Option<ThreadPool>,
}

/// Writes a `.crab` file.
///
/// The file is only complete after [`Encoder::finish`].
pub struct Encoder<W: Write> {
    output: W,
    header: FileHeader,
    settings: Arc<Settings>,
    packing: Packing,
    /// Packed samples that do not fill a frame yet.
    pending: Vec<u8>,
    buffers: Buffers,
    /// Frames that are being encoded.
    frames: OrderedResults<(FrameHeader, Vec<u8>)>,
    started_frames: u32,
    hasher: AudioHasher,
    samples: u64,
    frame_bytes: Vec<u32>,
}

impl<W: Write> Encoder<W> {
    /// Starts a file with the default options.
    ///
    /// The output is written in large pieces, so it does not need a buffer.
    pub fn new(output: W, format: AudioFormat) -> Result<Self, Error> {
        Self::with_options(output, format, EncoderOptions::default())
    }

    /// Fails if the audio format or an option is not supported, before anything is written.
    pub fn with_options(
        mut output: W,
        format: AudioFormat,
        options: EncoderOptions,
    ) -> Result<Self, Error> {
        format.check()?;
        if !options.settings.is_valid() {
            return Err(Error::InvalidInput("the settings are invalid"));
        }
        let frame_length = options.frame_length.unwrap_or_else(|| {
            (format.sample_rate * options.settings.frame_seconds()).max(MIN_DEFAULT_FRAME_LENGTH)
        });
        if !(1..=MAX_FRAME_LENGTH).contains(&frame_length) {
            return Err(Error::InvalidInput("the frame length is out of range"));
        }
        let header = FileHeader {
            format,
            frame_length,
        };
        let metadata = MetadataBlock::write_all(&options.metadata)?;
        output.write_all(&header.to_bytes())?;
        output.write_all(&metadata)?;
        Ok(Self {
            output,
            header,
            settings: Arc::new(options.settings),
            packing: Packing::new(&format),
            pending: Vec::new(),
            buffers: Buffers::default(),
            frames: OrderedResults::new(options.pool),
            started_frames: 0,
            hasher: AudioHasher::default(),
            samples: 0,
            frame_bytes: Vec::new(),
        })
    }

    /// Adds interleaved samples, in pieces of any size.
    ///
    /// After an error, the file cannot be completed.
    pub fn write(&mut self, mut samples: &[i32]) -> Result<(), Error> {
        let range = sample_range(self.header.format.bits.into());
        if !samples.iter().all(|sample| range.contains(sample)) {
            return Err(Error::InvalidInput(
                "a sample does not fit in the bit depth",
            ));
        }
        let full = self.header.frame_length as usize * self.packing.moment_bytes();
        while !samples.is_empty() {
            if self.pending.is_empty() {
                self.pending = self.buffers.take(full);
            }
            let room = (full - self.pending.len()) / self.packing.sample_bytes();
            let (now, later) = samples.split_at(samples.len().min(room));
            self.packing.pack(now, &mut self.pending);
            samples = later;
            if self.pending.len() == full {
                self.start_frame()?;
            }
        }
        Ok(())
    }

    /// Completes the file and returns the output.
    pub fn finish(mut self) -> Result<W, Error> {
        if !(self.pending.len()).is_multiple_of(self.packing.moment_bytes()) {
            return Err(Error::InvalidInput("the last sample lacks some channels"));
        }
        if !self.pending.is_empty() {
            self.start_frame()?;
        }
        while !self.frames.is_empty() {
            self.write_frame()?;
        }
        let footer = Footer {
            header: self.header,
            samples: self.samples,
            hash: self.hasher.finish(),
            frame_bytes: self.frame_bytes,
        };
        self.output.write_all(&footer.to_bytes())?;
        self.output.flush()?;
        Ok(self.output)
    }

    fn start_frame(&mut self) -> Result<(), Error> {
        let number = self.started_frames;
        if number == MAX_FRAMES {
            return Err(Error::InvalidInput("the audio is too long"));
        }
        self.started_frames += 1;
        self.hasher.update(&self.pending);
        let packing = self.packing;
        let samples = (self.pending.len() / packing.moment_bytes()) as u32;
        self.samples += u64::from(samples);

        let data = std::mem::take(&mut self.pending);
        let settings = Arc::clone(&self.settings);
        let buffers = self.buffers.clone();
        self.frames
            .add(samples as usize * packing.channels, move || {
                let payload = encode_frame(&data, packing, &settings);
                let checksum = crc32fast::hash(&data);
                buffers.give_back(data);
                let header = FrameHeader::new(number, samples, &payload, checksum);
                (header, payload)
            });
        if self.frames.is_full() {
            self.write_frame()?;
        }
        Ok(())
    }

    /// Writes the oldest frame, once it is ready.
    fn write_frame(&mut self) -> Result<(), Error> {
        if let Some((header, payload)) = self.frames.next() {
            self.output.write_all(&header.to_bytes())?;
            self.output.write_all(&payload)?;
            self.frame_bytes.push(header.total_bytes() as u32);
        }
        Ok(())
    }
}
