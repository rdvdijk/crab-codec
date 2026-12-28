//! Samples that are predicted with coefficients that the encoder stored in the frame.
//!
//! The encoder does the hard work, so decoding is much faster than with predictors that keep
//! learning. The price is the space for the coefficients.

use crate::coder::Coder;
use crate::simd::{Kernels, Task};
use crate::tables::{ENDS, OTHER_SIZES, OWN_SIZES};

/// How many past samples a prediction can use: of the channel itself, and of the other one.
pub const OWN: usize = OWN_SIZES.len();
pub const OTHER: usize = OTHER_SIZES.len();
/// Samples per channel that are coded in one run.
pub const PART: usize = 1 << 14;
/// Parts are divided into halves, quarters and so on, but not into smaller blocks than this.
pub const SMALLEST_BLOCK: usize = 1 << 10;
/// Values that are coded for one channel in a run: two for each sample, and some for coefficients.
pub const TYPICAL_STEPS: usize = 2 * PART + 2048;
/// Samples that must come before the first one of a part.
pub const PADDING: usize = OWN;

pub const MAX_SHIFT: u32 = 15;
const SHIFT_BITS: u32 = 4;
const COUNT_BITS: u32 = 6;

/// How one channel is predicted in one block.
#[derive(Clone, Default)]
pub struct Prediction {
    /// The coefficients are in units of 1/2^`shift`.
    pub shift: u32,
    /// In the order of [`input`]. The rest is 0.
    pub coefficients: Vec<i32>,
}

pub struct Block {
    pub length: usize,
    /// One for each channel.
    pub predictions: Vec<Prediction>,
}

/// What coefficient `i` belongs to: the other channel or not, and how many samples back, minus 1.
/// The most useful ones come first, so that only the last ones can be left out.
#[inline(always)]
pub fn input(i: usize, has_other: bool) -> (bool, usize) {
    match (has_other, i % 3) {
        (false, _) => (false, i),
        (true, 1) => (true, i / 3),
        (true, _) => (false, i - i.div_ceil(3)),
    }
}

pub fn max_coefficients(has_other: bool) -> usize {
    if has_other { OWN + OTHER } else { OWN }
}

/// The usual size of a coefficient, in units of 1/256.
#[inline(always)]
pub fn usual_size((is_other, back): (bool, usize)) -> u64 {
    let sizes = if is_other {
        &OTHER_SIZES[..]
    } else {
        &OWN_SIZES[..]
    };
    sizes[back].into()
}

/// Averages of the recent magnitudes of what is left over in a channel, in units of 1/65536.
#[derive(Clone, Default)]
pub struct Averages {
    fast: u64,
    slow: u64,
    coded: u32,
}

impl Averages {
    #[inline(always)]
    fn code(&mut self, coder: &mut impl Coder, value: i32) -> i32 {
        let value = code_number(coder, value, self.fast, self.slow);
        let magnitude = u64::from((value ^ value >> 31) as u32) << 16;
        self.coded = self.coded.saturating_add(1);
        // A plain average at first, so that the start of a frame adapts quickly.
        let fastest_useful = self.coded.ilog2();
        for (average, shift) in [(&mut self.fast, 3), (&mut self.slow, 6)] {
            let shift = fastest_useful.min(shift);
            *average = *average - (*average >> shift) + (magnitude >> shift);
        }
        value
    }
}

/// Codes a number with fixed probabilities that depend on the averages.
#[inline(always)]
fn code_number(coder: &mut impl Coder, value: i32, fast: u64, slow: u64) -> i32 {
    const LAST: u32 = 15;
    let scaled = (fast * 3 + slow * 5) / 8 + (1 << 12);
    let log2 = scaled.ilog2();
    let split = log2.saturating_sub(16);
    let level = (log2 - split - 12) * 4 + (scaled >> (log2 - 2) & 3) as u32;
    let (fast, slow) = (fast + 4096, slow + 4096);
    let trend = usize::from(4 * fast >= 3 * slow) + usize::from(2 * fast >= 3 * slow);
    let ends = &ENDS.0[(level as usize * 3 + trend).min(ENDS.0.len() - 1)];

    // Pairs 0 with -1, 1 with -2 and so on.
    let number = (value << 1 ^ value >> 31) as u32;
    let quotient = number >> split;
    let symbol = coder.symbol(quotient.min(LAST) as usize, ends) as u32;
    let quotient = if symbol < LAST {
        symbol
    } else {
        let extra = quotient.wrapping_sub(LAST);
        let bits = coder.raw(32 - extra.leading_zeros(), 5);
        LAST.wrapping_add(coder.raw(extra, bits))
    };
    let number = quotient << split | coder.raw(number, split);
    ((number >> 1) ^ (number & 1).wrapping_neg()) as i32
}

/// Codes how a part is divided into blocks. `known` has their lengths, and is empty for a decoder.
fn code_lengths(coder: &mut impl Coder, known: &[Block], samples: usize) -> Vec<usize> {
    fn divide(
        coder: &mut impl Coder,
        known: &mut std::slice::Iter<Block>,
        size: usize,
        left: usize,
        lengths: &mut Vec<usize>,
    ) {
        let half = size / 2;
        if size > SMALLEST_BLOCK {
            if left <= half {
                return divide(coder, known, half, left, lengths);
            }
            let next = known.as_slice().first();
            let is_divided = next.is_some_and(|block| block.length < size.min(left));
            if coder.raw(is_divided.into(), 1) == 1 {
                divide(coder, known, half, half, lengths);
                return divide(coder, known, half, left - half, lengths);
            }
        }
        known.next();
        lengths.push(size.min(left));
    }

    let mut lengths = Vec::new();
    divide(coder, &mut known.iter(), PART, samples, &mut lengths);
    lengths
}

/// Coefficients in order of time, with zeros for those that the encoder left out.
struct Weights {
    own: [i32; OWN],
    other: [i32; OTHER],
    shift: u32,
}

impl Weights {
    /// Returns `None` if the input is invalid.
    #[inline(always)]
    fn code(coder: &mut impl Coder, known: Option<&Prediction>, has_other: bool) -> Option<Self> {
        let known_count = known.map_or(0, |known| known.coefficients.len());
        let shift = coder.raw(known.map_or(0, |known| known.shift), SHIFT_BITS);
        let count = coder.raw(known_count as u32, COUNT_BITS) as usize;
        if count > max_coefficients(has_other) {
            return None;
        }
        let mut weights = Self {
            own: [0; OWN],
            other: [0; OTHER],
            shift,
        };
        // How large the coefficients are compared with their usual size, in units of 1/256.
        let mut ratio = 256;
        for i in (0..count).rev() {
            let input = input(i, has_other);
            let usual = usual_size(input);
            let expected = (usual * ratio) << shift;
            let known = known.map_or(0, |known| known.coefficients[i]);
            let coefficient = code_number(coder, known, expected, expected);
            let seen = (u64::from(coefficient.unsigned_abs()) << 16) / (usual << shift);
            ratio = (ratio - ratio / 8 + seen.min(2560) / 8).max(32);
            match input {
                (false, back) => weights.own[OWN - 1 - back] = coefficient,
                (true, back) => weights.other[OTHER - 1 - back] = coefficient,
            }
        }
        Some(weights)
    }

    /// `own` and `other` are the samples that the prediction is based on.
    ///
    /// `WIDE` calculates with 64 bits instead of 32.
    #[inline(always)]
    fn predict<const WIDE: bool>(
        &self,
        kernels: impl Kernels,
        own: &[i32; OWN],
        other: &[i32; OTHER],
    ) -> i32 {
        // Rounded up, because the probabilities expect as many errors of -1 as of 0.
        let round = (1 << self.shift) - 1;
        let (weights, samples) = ((&self.own, &self.other), (own, other));
        if WIDE {
            let sum = kernels.wide_sum(weights, samples) + i64::from(round);
            // Keeps the difference from the sample small enough for the coder.
            (sum >> self.shift).clamp(-(1 << 23), 1 << 23) as i32
        } else {
            kernels.sum(weights, samples).wrapping_add(round) >> self.shift
        }
    }
}

/// Codes one part of one or two channels.
///
/// Each window starts with [`PADDING`] samples from before the part. The encoder leaves the samples
/// after them as they are, and the decoder fills them in. The output is the coder, or `None` if the
/// input is invalid.
pub struct CodePart<'a, C> {
    /// Not a reference, because the compiler can then keep it in registers.
    pub coder: C,
    pub windows: &'a mut [Vec<i32>],
    pub averages: &'a mut [Averages],
    /// Samples are in `-limit..limit`.
    pub limit: i32,
    /// Empty for a decoder.
    pub blocks: &'a [Block],
}

impl<C: Coder> Task for CodePart<'_, C> {
    type Output = Option<C>;

    #[inline(always)]
    fn run<K: Kernels>(self, kernels: K) -> Option<C> {
        let (limit, mut coder) = (self.limit, self.coder);
        let mut at = PADDING;
        coder.set_lane(0);
        let lengths = code_lengths(&mut coder, self.blocks, self.windows[0].len() - PADDING);
        for (i, length) in lengths.into_iter().enumerate() {
            let known = self.blocks.get(i).map(|block| &block.predictions);
            let has_other = self.windows.len() == 2;
            let mut weights = |channel| {
                coder.set_lane(channel);
                Weights::code(&mut coder, known.map(|known| &known[channel]), has_other)
            };
            let range = at..at + length;
            // Predictions of up to 16 bits have room for a shift of 15 bits.
            let wide = limit > 1 << 15;
            match (&mut *self.windows, &mut *self.averages) {
                ([own], [averages]) => {
                    let weights = weights(0)?;
                    if wide {
                        coder = code_alone::<true, _>(
                            kernels, coder, own, averages, &weights, limit, range,
                        );
                    } else {
                        coder = code_alone::<false, _>(
                            kernels, coder, own, averages, &weights, limit, range,
                        );
                    }
                }
                ([first, second], [a, b]) => {
                    let weights = [weights(0)?, weights(1)?];
                    let windows = [first, second];
                    if wide {
                        coder = code_pair::<true, _>(
                            kernels,
                            coder,
                            windows,
                            [a, b],
                            &weights,
                            limit,
                            range,
                        );
                    } else {
                        coder = code_pair::<false, _>(
                            kernels,
                            coder,
                            windows,
                            [a, b],
                            &weights,
                            limit,
                            range,
                        );
                    }
                }
                _ => unreachable!("one or two channels are coded together"),
            }
            at += length;
        }
        Some(coder)
    }
}

/// The `N` samples before `end`.
#[inline(always)]
fn before<const N: usize>(samples: &[i32], end: usize) -> &[i32; N] {
    samples[..end].last_chunk().expect("the padding is longer")
}

/// Codes a sample that differs from its prediction.
#[inline(always)]
fn code_sample<C: Coder>(
    coder: &mut C,
    averages: &mut Averages,
    sample: &mut i32,
    prediction: i32,
    limit: i32,
) {
    let left_over = averages.code(coder, sample.wrapping_sub(prediction));
    // The encoder would only slow itself down by writing what is already there.
    if C::DECODES {
        // Damaged input can give impossible samples, which must not overflow later sums.
        *sample = prediction.wrapping_add(left_over).clamp(-limit, limit - 1);
    }
}

#[inline(always)]
fn code_alone<const WIDE: bool, C: Coder>(
    kernels: impl Kernels,
    mut coder: C,
    own: &mut [i32],
    averages: &mut Averages,
    weights: &Weights,
    limit: i32,
    range: std::ops::Range<usize>,
) -> C {
    let mut local = averages.clone();
    for at in range {
        let prediction = weights.predict::<WIDE>(kernels, before(own, at), &[0; OTHER]);
        code_sample(&mut coder, &mut local, &mut own[at], prediction, limit);
    }
    *averages = local;
    coder
}

#[inline(always)]
fn code_pair<const WIDE: bool, C: Coder>(
    kernels: impl Kernels,
    mut coder: C,
    [first, second]: [&mut Vec<i32>; 2],
    [a, b]: [&mut Averages; 2],
    weights: &[Weights; 2],
    limit: i32,
    range: std::ops::Range<usize>,
) -> C {
    // The compiler can then leave out most checks.
    let (first, second) = (&mut first[..range.end], &mut second[..range.end]);
    let mut local = [a.clone(), b.clone()];
    for at in range {
        let prediction = weights[0].predict::<WIDE>(kernels, before(first, at), before(second, at));
        coder.set_lane(0);
        code_sample(&mut coder, &mut local[0], &mut first[at], prediction, limit);
        // The current sample of the first channel is already known.
        let other = before(first, at + 1);
        let prediction = weights[1].predict::<WIDE>(kernels, before(second, at), other);
        coder.set_lane(1);
        code_sample(
            &mut coder,
            &mut local[1],
            &mut second[at],
            prediction,
            limit,
        );
    }
    [*a, *b] = local;
    coder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coefficients_have_distinct_inputs() {
        for has_other in [false, true] {
            let mut inputs: Vec<_> = (0..max_coefficients(has_other))
                .map(|i| input(i, has_other))
                .collect();
            inputs.sort();
            inputs.dedup();
            assert_eq!(inputs.len(), max_coefficients(has_other));
            for input in inputs {
                assert!(usual_size(input) > 0);
            }
        }
    }

    #[test]
    fn every_symbol_is_possible() {
        for ends in ENDS.0 {
            assert!(ends[0] > 0 && ends[15] == 1 << 15);
            assert!(ends.is_sorted_by(|a, b| a < b));
        }
    }
}
