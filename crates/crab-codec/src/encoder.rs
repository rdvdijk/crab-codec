use crate::container::{
    FileHeader, Footer, FrameHeader, MAX_FRAME_LENGTH, MAX_FRAMES, MetadataBlock,
};
use crate::error::Error;
use crate::format::{AudioFormat, AudioHasher};
use crate::frame::{encode_frame, sample_range};
use crate::settings::Settings;
use std::io::Write;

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
}

/// Writes a `.crab` file.
///
/// The file is only complete after [`Encoder::finish`].
pub struct Encoder<W: Write> {
    output: W,
    header: FileHeader,
    settings: Settings,
    /// Interleaved samples that do not fill a frame yet.
    pending: Vec<i32>,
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
        output.write_all(&header.to_bytes())?;
        for block in &options.metadata {
            if block.kind == 0 {
                return Err(Error::InvalidInput("metadata blocks cannot have kind 0"));
            }
            output.write_all(&MetadataBlock::header(block.kind, &block.data)?)?;
            output.write_all(&block.data)?;
        }
        output.write_all(&MetadataBlock::end())?;
        Ok(Self {
            output,
            header,
            settings: options.settings,
            pending: Vec::new(),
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
            let (now, later) = samples.split_at(samples.len().min(full - self.pending.len()));
            self.pending.extend(now);
            samples = later;
            if self.pending.len() == full {
                self.write_frame()?;
            }
        }
        Ok(())
    }

    /// Completes the file and returns the output.
    pub fn finish(mut self) -> Result<W, Error> {
        if !self.pending.len().is_multiple_of(self.channels()) {
            return Err(Error::InvalidInput("the last sample lacks some channels"));
        }
        if !self.pending.is_empty() {
            self.write_frame()?;
        }
        let footer = Footer {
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

    fn write_frame(&mut self) -> Result<(), Error> {
        let number = self.frame_bytes.len() as u32;
        if number == MAX_FRAMES {
            return Err(Error::InvalidInput("the audio is too long"));
        }
        let count = self.channels();
        let channels: Vec<Vec<_>> = (0..count)
            .map(|channel| {
                let samples = self.pending[channel..].iter();
                samples.step_by(count).copied().collect()
            })
            .collect();
        let slices: Vec<_> = channels.iter().map(Vec::as_slice).collect();
        let payload = encode_frame(&slices, self.header.format.bits.into(), &self.settings);

        let samples = channels[0].len() as u32;
        let mut frame = FrameHeader::new(number, samples, &payload)
            .to_bytes()
            .to_vec();
        frame.extend(payload);
        self.output.write_all(&frame)?;

        self.hasher.update(&self.pending);
        self.pending.clear();
        self.samples += u64::from(samples);
        self.frame_bytes.push(frame.len() as u32);
        Ok(())
    }
}
