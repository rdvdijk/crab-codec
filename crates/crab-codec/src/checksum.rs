//! Checksums of many overlapping parts of the same data.

use crc32fast::Hasher;

const STEP: usize = 1 << 12;

/// Calculates CRC-32 checksums of ranges of a stream without reading any byte many times.
///
/// While searching a damaged file, anything that looks like a frame header claims a range to check.
/// A file can be made in which these ranges are long and overlap, and checking each of them
/// separately would take a time that grows with the square of its size.
#[derive(Default)]
pub struct RangeChecksums {
    /// The offset in the stream from which `prefixes` count.
    start: u64,
    /// The checksums of the first 0, 1, 2, ... steps after `start`.
    prefixes: Vec<u32>,
}

impl RangeChecksums {
    /// The checksum of `data[from..]`, where `data` starts at `offset` in the stream.
    ///
    /// The offset must not decrease between calls, unless there is a `clear` between them.
    pub fn of(&mut self, data: &[u8], offset: u64, from: usize) -> u32 {
        let end = offset + data.len() as u64;
        self.forget_before(offset);
        while self.covered() + STEP as u64 <= end {
            let at = (self.covered() - offset) as usize;
            let last = *self.prefixes.last().expect("there is always one");
            self.prefixes.push(extend(last, &data[at..at + STEP]));
        }

        let step_after = (offset + from as u64 - self.start).div_ceil(STEP as u64) as usize;
        let position = |step: usize| (self.start + (step * STEP) as u64 - offset) as usize;
        let middle = position(step_after);
        if middle >= data.len() {
            return crc32fast::hash(&data[from..]);
        }
        let step_before = ((end - self.start) / STEP as u64) as usize;
        let whole = extend(self.prefixes[step_before], &data[position(step_before)..]);
        let first = crc32fast::hash(&data[from..middle]);
        // `combine` is linear: this replaces what comes before `middle` in `whole` by `first`.
        let mut hasher = Hasher::new_with_initial(first ^ self.prefixes[step_after]);
        let rest = (data.len() - middle) as u64;
        hasher.combine(&Hasher::new_with_initial_len(whole, rest));
        hasher.finalize()
    }

    pub fn clear(&mut self) {
        self.prefixes.clear();
    }

    fn covered(&self) -> u64 {
        self.start + ((self.prefixes.len() - 1) * STEP) as u64
    }

    fn forget_before(&mut self, offset: u64) {
        if self.prefixes.is_empty() || self.covered() < offset {
            self.start = offset;
            self.prefixes.clear();
            self.prefixes.push(0);
        }
        let old = ((offset - self.start) / STEP as u64) as usize;
        if old > self.prefixes.len() / 2 {
            self.prefixes.drain(..old);
            self.start += (old * STEP) as u64;
        }
    }
}

fn extend(checksum: u32, bytes: &[u8]) -> u32 {
    let mut hasher = Hasher::new_with_initial(checksum);
    hasher.update(bytes);
    hasher.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crab_test_signals::Noise;

    #[test]
    fn ranges_have_the_same_checksum_as_separate_data() {
        let mut stream = vec![0; 100_000];
        blake3::Hasher::new().finalize_xof().fill(&mut stream);
        let mut noise = Noise::new(1);
        let mut below = |limit: usize| noise.next_u32() as usize % limit;
        for _ in 0..200 {
            let mut checksums = RangeChecksums::default();
            let mut offset = 0;
            while offset < stream.len() {
                let mut length = below(stream.len() - offset) + 1;
                if below(2) == 0 {
                    length = length.min(5_000);
                }
                let data = &stream[offset..offset + length];
                let from = below(length + 1).min(below(10_000));
                let expected = crc32fast::hash(&data[from..]);
                assert_eq!(checksums.of(data, offset as u64, from), expected);
                let largest_step = [10, 1_000, 20_000][below(3)];
                offset += below(largest_step);
            }
        }
    }
}
