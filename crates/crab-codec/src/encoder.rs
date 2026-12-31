use crate::buffers::Buffers;
use crate::container::{
    FileHeader, Footer, FrameHeader, MAX_FRAME_LENGTH, MAX_FRAMES, METADATA_START, MetadataBlock,
};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::{encode_frame, sample_range};
use crate::packed::Packing;
use crate::pool::{OrderedResults, ThreadPool};
use crate::settings::Settings;
use crate::summary::Summary;
use std::fmt;
use std::io::{self, Seek, SeekFrom, Write};
use std::sync::Arc;

/// Keeps very low sample rates from spending most of the file on frame headers.
const MIN_DEFAULT_FRAME_LENGTH: u32 = 1 << 14;

/// How to encode a file, and what to store with it. The default is the preset `normal`.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EncoderOptions {
    /// How to compress the audio.
    pub settings: Settings,
    /// Samples per channel in each frame. If this is `None`, about 4 seconds for settings with a filter
    /// of 1,024 taps or more, and 2 seconds for others.
    pub frame_length: Option<u32>,
    /// Tags, pictures and other data to store before the audio.
    pub metadata: Vec<MetadataBlock>,
    /// The number of samples per channel, if it is known before. It is only for the line of text at
    /// the start of the file, and [`Encoder::finish_with_summary`] corrects it.
    pub total_samples: Option<u64>,
    /// Encodes on these threads instead of the calling one. The memory in use grows with their number.
    pub pool: Option<ThreadPool>,
}

/// Writes a `.crab` file.
///
/// The file is only complete after [`Encoder::finish`] or [`Encoder::finish_with_summary`].
pub struct Encoder<W: Write> {
    output: W,
    header: FileHeader,
    summary: Summary,
    metadata_bytes: usize,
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
    /// The sum of `frame_bytes`.
    all_frame_bytes: u64,
    /// Whether a frame is missing in the output, so that the file can never be completed.
    write_failed: bool,
}

impl<W: Write> fmt::Debug for Encoder<W> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Encoder")
            .field("format", &self.header.format)
            .field("settings", &self.settings)
            .field("samples", &self.samples)
            .finish_non_exhaustive()
    }
}

impl<W: Write> Encoder<W> {
    /// Starts a file with the default options.
    ///
    /// The output is written in large pieces, so it does not need a buffer.
    ///
    /// # Errors
    ///
    /// The same as [`Encoder::with_options`].
    pub fn new(output: W, format: AudioFormat) -> Result<Self, Error> {
        Self::with_options(output, format, EncoderOptions::default())
    }

    /// Starts a file.
    ///
    /// # Errors
    ///
    /// If the audio format or an option is not supported, before anything is written, or if writing
    /// fails.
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
        let summary = Summary {
            format,
            preset: options.settings.name(),
            samples: options.total_samples,
            frame_bytes: None,
        };
        output.write_all(&summary.to_bytes())?;
        output.write_all(&header.to_bytes())?;
        output.write_all(&metadata)?;
        Ok(Self {
            output,
            header,
            summary,
            metadata_bytes: metadata.len(),
            settings: Arc::new(options.settings),
            packing: Packing::new(&format),
            pending: Vec::new(),
            buffers: Buffers::default(),
            frames: OrderedResults::new(options.pool),
            started_frames: 0,
            hasher: AudioHasher::default(),
            samples: 0,
            frame_bytes: Vec::new(),
            all_frame_bytes: 0,
            write_failed: false,
        })
    }

    /// Adds interleaved samples, in pieces of any size.
    ///
    /// A sample that does not fit in the bit depth is refused before anything changes. After an error
    /// of the output, the file cannot be completed, and all later calls fail too.
    pub fn write(&mut self, mut samples: &[i32]) -> Result<(), Error> {
        let range = sample_range(self.header.format.bits.into());
        if !samples.iter().all(|sample| range.contains(sample)) {
            return Err(Error::InvalidInput(
                "a sample does not fit in the bit depth",
            ));
        }
        self.check_output()?;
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

    /// The size of the frames that were written so far, as a part of the size of their audio. `None`
    /// before the first frame.
    ///
    /// With a pool, this is less than the audio that the encoder got, because frames are written once
    /// they are ready.
    pub fn compression(&self) -> Option<f64> {
        // Only the last frame can be shorter, and that is not written before the end.
        let moments = self.frame_bytes.len() as f64 * f64::from(self.header.frame_length);
        let audio_bytes = moments * self.packing.moment_bytes() as f64;
        (audio_bytes > 0.0).then_some(self.all_frame_bytes as f64 / audio_bytes)
    }

    /// Completes the file and returns the output.
    ///
    /// Use [`Encoder::finish_with_summary`] if the output can go back to its start.
    pub fn finish(self) -> Result<W, Error> {
        self.write_rest().map(|(output, ..)| output)
    }

    /// Completes the file, with the number of samples and the compression in the line of text at its
    /// start. Returns the output, positioned after the file.
    pub fn finish_with_summary(self) -> Result<W, Error>
    where
        W: Seek,
    {
        let (mut output, summary, size) = self.write_rest()?;
        // The file does not have to start where the output does.
        output.seek(SeekFrom::Current(-size))?;
        let summary = summary.to_bytes();
        output.write_all(&summary)?;
        output.seek(SeekFrom::Current(size - summary.len() as i64))?;
        output.flush()?;
        Ok(output)
    }

    /// Returns the output, what is now known about the audio, and the size of the file.
    fn write_rest(mut self) -> Result<(W, Summary, i64), Error> {
        self.check_output()?;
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
        let footer = footer.to_bytes();
        self.output.write_all(&footer)?;
        self.output.flush()?;
        let summary = Summary {
            samples: Some(self.samples),
            frame_bytes: Some(self.all_frame_bytes),
            ..self.summary
        };
        let around_frames = METADATA_START + self.metadata_bytes + footer.len();
        let size = around_frames as u64 + self.all_frame_bytes;
        Ok((self.output, summary, size as i64))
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

    fn check_output(&self) -> io::Result<()> {
        if self.write_failed {
            return Err(io::Error::other("an earlier write failed"));
        }
        Ok(())
    }

    /// Writes the oldest frame, once it is ready.
    fn write_frame(&mut self) -> Result<(), Error> {
        if let Some((header, payload)) = self.frames.next() {
            // The frame is lost if one of these fails.
            self.write_failed = true;
            self.output.write_all(&header.to_bytes())?;
            self.output.write_all(&payload)?;
            self.write_failed = false;
            self.frame_bytes.push(header.total_bytes() as u32);
            self.all_frame_bytes += header.total_bytes() as u64;
        }
        Ok(())
    }
}
