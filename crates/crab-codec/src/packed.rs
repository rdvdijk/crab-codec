use crate::format::AudioFormat;

/// Interleaved little-endian signed integers of whole bytes.
///
/// Frames wait in this form, because it takes less memory than an `i32` for each sample. The hash
/// of the audio covers the same bytes.
#[derive(Clone, Copy)]
pub struct Packing {
    pub channels: usize,
    pub bits: u32,
}

impl Packing {
    pub fn new(format: &AudioFormat) -> Self {
        Self {
            channels: format.channels.into(),
            bits: format.bits.into(),
        }
    }

    pub fn sample_bytes(self) -> usize {
        self.bits.div_ceil(8) as usize
    }

    /// The size of one sample of every channel.
    pub fn moment_bytes(self) -> usize {
        self.channels * self.sample_bytes()
    }

    pub fn pack(self, samples: &[i32], out: &mut Vec<u8>) {
        write_samples(samples.iter().copied(), self.sample_bytes(), out);
    }

    /// The samples of all channels, still interleaved.
    pub fn unpack(self, data: &[u8]) -> impl Iterator<Item = i32> + Clone {
        data.chunks_exact(self.sample_bytes()).map(read_sample)
    }

    pub fn channel(self, data: &[u8], channel: usize) -> impl Iterator<Item = i32> + Clone {
        let start = channel * self.sample_bytes();
        data.chunks_exact(self.moment_bytes())
            .map(move |moment| read_sample(&moment[start..start + self.sample_bytes()]))
    }

    /// Replaces the first samples of a channel.
    pub fn set_channel(self, data: &mut [u8], channel: usize, samples: impl Iterator<Item = i32>) {
        fn set<'a, const N: usize>(
            moments: impl Iterator<Item = &'a mut [u8]>,
            start: usize,
            samples: impl Iterator<Item = i32>,
        ) {
            for (moment, sample) in moments.zip(samples) {
                moment[start..start + N].copy_from_slice(&sample.to_le_bytes()[..N]);
            }
        }
        let start = channel * self.sample_bytes();
        let moments = data.chunks_exact_mut(self.moment_bytes());
        match self.sample_bytes() {
            1 => set::<1>(moments, start, samples),
            2 => set::<2>(moments, start, samples),
            _ => set::<3>(moments, start, samples),
        }
    }
}

/// Adds the lowest bytes of each sample to `out`, at most 4.
///
/// The number of bytes is fixed inside the loop, because it is slow to copy an unknown number.
pub fn write_samples(
    samples: impl ExactSizeIterator<Item = i32>,
    sample_bytes: usize,
    out: &mut Vec<u8>,
) {
    fn write<const N: usize>(samples: impl Iterator<Item = i32>, out: &mut [u8]) {
        for (bytes, sample) in out.as_chunks_mut::<N>().0.iter_mut().zip(samples) {
            bytes.copy_from_slice(&sample.to_le_bytes()[..N]);
        }
    }
    let start = out.len();
    out.resize(start + samples.len() * sample_bytes, 0);
    let out = &mut out[start..];
    match sample_bytes {
        1 => write::<1>(samples, out),
        2 => write::<2>(samples, out),
        3 => write::<3>(samples, out),
        4 => write::<4>(samples, out),
        _ => unreachable!("samples have 1 to 4 bytes"),
    }
}

/// Reads a sample of 1 to 3 bytes.
#[inline(always)]
pub fn read_sample(bytes: &[u8]) -> i32 {
    match *bytes {
        [a] => i32::from(a as i8),
        [a, b] => i32::from(i16::from_le_bytes([a, b])),
        [a, b, c] => i32::from_le_bytes([0, a, b, c]) >> 8,
        _ => unreachable!("samples have at most 24 bits"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_keeps_all_samples() {
        for bits in [8, 12, 16, 20, 24] {
            let limit = 1 << (bits - 1);
            let samples = [-limit, limit - 1, -1, 0, 1, limit / 3];
            for channels in [1, 2, 3] {
                let packing = Packing { channels, bits };
                let mut data = Vec::new();
                packing.pack(&samples, &mut data);
                assert_eq!(data.len(), 6 * bits.div_ceil(8) as usize);
                assert!(packing.unpack(&data).eq(samples));

                let mut copy = vec![0; data.len()];
                for channel in 0..channels {
                    let one = packing.channel(&data, channel);
                    assert!(
                        one.clone()
                            .eq(samples[channel..].iter().copied().step_by(channels))
                    );
                    packing.set_channel(&mut copy, channel, one);
                }
                assert_eq!(copy, data);
            }
        }
    }
}
