use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AudioFormat {
    /// Samples per second of each channel, from 1 to 768,000.
    pub sample_rate: u32,
    /// From 1 to 8.
    pub channels: u8,
    /// Bits per sample, from 8 to 24.
    pub bits: u8,
    /// The speakers that the channels belong to, as in `dwChannelMask` of a WAV file. 0 if unknown.
    pub channel_mask: u32,
}

impl AudioFormat {
    pub fn new(sample_rate: u32, channels: u8, bits: u8) -> Self {
        Self {
            sample_rate,
            channels,
            bits,
            channel_mask: 0,
        }
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        let unsupported = |reason| Err(Error::UnsupportedAudio(reason));
        if !(1..=768_000).contains(&self.sample_rate) {
            return unsupported("the sample rate must be from 1 to 768,000 Hz");
        }
        if !(1..=8).contains(&self.channels) {
            return unsupported("the number of channels must be from 1 to 8");
        }
        if !(8..=24).contains(&self.bits) {
            return unsupported("the bit depth must be from 8 to 24");
        }
        Ok(())
    }
}

/// Hashes audio as interleaved little-endian signed integers of whole bytes.
///
/// FLAC calculates its MD5 over the same bytes.
pub struct AudioHasher {
    hasher: blake3::Hasher,
    sample_bytes: usize,
    bytes: Vec<u8>,
}

impl AudioHasher {
    pub fn new(format: &AudioFormat) -> Self {
        Self {
            hasher: blake3::Hasher::new(),
            sample_bytes: usize::from(format.bits.div_ceil(8)),
            bytes: Vec::new(),
        }
    }

    pub fn update(&mut self, samples: &[i32]) {
        self.bytes.clear();
        for sample in samples {
            self.bytes
                .extend(&sample.to_le_bytes()[..self.sample_bytes]);
        }
        self.hasher.update(&self.bytes);
    }

    pub fn finish(&self) -> [u8; 32] {
        self.hasher.finalize().into()
    }
}
