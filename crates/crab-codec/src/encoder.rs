use crate::buffers::Buffers;
use crate::container::{
    FileHeader, Footer, FrameHeader, MAX_FRAME_LENGTH, MAX_FRAMES, MetadataBlock,
};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::{encode_frame, sample_range};
use crate::least_squares::PADDING;
use crate::pool::{OrderedResults, ThreadPool};
use crate::settings::Settings;
use std::io::Write;
use std::sync::Arc;

const FRAME_SECONDS: u32 = 4;
/// Keeps very low sample rates from spending most of the file on frame headers.
const MIN_DEFAULT_FRAME_LENGTH: u32 = 1 << 14;

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EncoderOptions {
    pub settings: Settings,
    /// Samples per channel in each frame. About 4 seconds if this is `None`.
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
    /// Channels that do not fill a frame yet, in the form that [`encode_frame`] needs. Empty
    /// between two frames.
    pending: Vec<Vec<i32>>,
    /// Samples of all channels together in `pending`.
    pending_samples: usize,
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
            return Err(Error::InvalidInput("the filter settings are invalid"));
        }
        let frame_length = options
            .frame_length
            .unwrap_or_else(|| (format.sample_rate * FRAME_SECONDS).max(MIN_DEFAULT_FRAME_LENGTH));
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
            pending: Vec::new(),
            pending_samples: 0,
            buffers: Buffers::default(),
            frames: OrderedResults::new(options.pool),
            started_frames: 0,
            hasher: AudioHasher::new(&format),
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
        let full = self.header.frame_length as usize * self.channels();
        while !samples.is_empty() {
            let (now, later) = samples.split_at(samples.len().min(full - self.pending_samples));
            self.add_to_pending(now);
            self.hasher.update(now);
            samples = later;
            if self.pending_samples == full {
                self.start_frame()?;
            }
        }
        Ok(())
    }

    /// Completes the file and returns the output.
    pub fn finish(mut self) -> Result<W, Error> {
        if !self.pending_samples.is_multiple_of(self.channels()) {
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

    fn channels(&self) -> usize {
        self.header.format.channels.into()
    }

    fn add_to_pending(&mut self, samples: &[i32]) {
        let count = self.channels();
        if self.pending.is_empty() {
            let length = PADDING + self.header.frame_length as usize;
            self.pending = (0..count)
                .map(|_| {
                    let mut channel = self.buffers.take(length);
                    channel.resize(PADDING, 0);
                    channel
                })
                .collect();
        }
        let next = self.pending_samples % count;
        for (i, channel) in self.pending.iter_mut().enumerate() {
            let first = (i + count - next) % count;
            channel.extend(samples.iter().skip(first).step_by(count));
        }
        self.pending_samples += samples.len();
    }

    fn start_frame(&mut self) -> Result<(), Error> {
        let number = self.started_frames;
        if number == MAX_FRAMES {
            return Err(Error::InvalidInput("the audio is too long"));
        }
        self.started_frames += 1;
        let total = std::mem::take(&mut self.pending_samples);
        let samples = (total / self.channels()) as u32;
        self.samples += u64::from(samples);

        let mut channels = std::mem::take(&mut self.pending);
        let bits = self.header.format.bits.into();
        let settings = Arc::clone(&self.settings);
        let buffers = self.buffers.clone();
        self.frames.add(total, move || {
            let payload = encode_frame(&mut channels, bits, &settings);
            buffers.give_back(channels);
            (FrameHeader::new(number, samples, &payload), payload)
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
