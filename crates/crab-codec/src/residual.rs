//! Adaptive model for the prediction errors.
//!
//! The magnitude is split into a quotient and low bits by a power of two that follows the recent
//! magnitudes. The quotient is coded in unary and the two highest low bits after it, all with
//! learned probabilities. The other low bits and the sign are practically random.

use crate::coder::Coder;

const NODES: usize = 32;
const CONTEXTS: usize = 24 * 8;
const MAX_QUOTIENT: u32 = 28;

/// Averages of the recent magnitudes, in units of 1/65536, from fast to slow.
const AVERAGE_SHIFTS: [u32; 4] = [2, 4, 6, 9];

pub struct ResidualModel {
    averages: [u64; 4],
    coded: u32,
    quotient: [Vec<Probability>; 2],
    low_bits: [[Probability; 3]; NODES],
}

impl ResidualModel {
    pub fn new() -> Self {
        Self {
            averages: [0; 4],
            coded: 0,
            quotient: [const { Probability::EVEN }; 2].map(|even| vec![even; CONTEXTS * NODES]),
            low_bits: [[Probability::EVEN; 3]; NODES],
        }
    }

    #[inline(always)]
    pub fn code(&mut self, coder: &mut impl Coder, value: i32) -> i32 {
        let [fastest, fast, slow, slowest] = self.averages;
        let split = log2_quarters((slow * 5 + fast * 3) / 8) / 4;
        // How large the average is compared with the split, in steps per factor of two.
        let level = |average: u64, steps: u32, offset: u32, count: u32| {
            let level = (log2_quarters(average) + 4 * offset).saturating_sub(4 * split);
            (level * steps / 4).min(count - 1) as usize
        };
        let contexts = [
            level(fast, 4, 2, 24) * 8 + level(slowest, 2, 2, 8),
            level(slow, 4, 2, 24) * 8 + level(fastest, 1, 3, 8),
        ];

        let magnitude = value.unsigned_abs();
        let quotient = self.code_quotient(coder, magnitude >> split, contexts);
        let low = self.code_low_bits(coder, magnitude, quotient, split);
        let magnitude = quotient << split | low;
        let negative = magnitude != 0 && coder.raw(u32::from(value < 0), 1) == 1;

        self.update_averages(magnitude);
        let value = magnitude as i32;
        if negative {
            value.wrapping_neg()
        } else {
            value
        }
    }

    #[inline(always)]
    fn code_quotient(&mut self, coder: &mut impl Coder, value: u32, contexts: [usize; 2]) -> u32 {
        let [first, second] = &mut self.quotient;
        let first = &mut first[contexts[0] * NODES..][..NODES];
        let second = &mut second[contexts[1] * NODES..][..NODES];
        for quotient in 0..MAX_QUOTIENT {
            let (a, b) = (
                &mut first[quotient as usize],
                &mut second[quotient as usize],
            );
            let one = (a.value() + b.value()) / 2;
            let more = coder.bit(value > quotient, one as u16);
            a.update(more);
            b.update(more);
            if !more {
                return quotient;
            }
        }
        let extra = value.wrapping_sub(MAX_QUOTIENT);
        let bits = coder.raw(32 - extra.leading_zeros(), 5);
        MAX_QUOTIENT.wrapping_add(coder.raw(extra, bits))
    }

    #[inline(always)]
    fn code_low_bits(
        &mut self,
        coder: &mut impl Coder,
        magnitude: u32,
        quotient: u32,
        split: u32,
    ) -> u32 {
        let models = &mut self.low_bits[(quotient as usize).min(NODES - 1)];
        let mut low = 0;
        let mut node = 0;
        for done in 0..split.min(2) {
            let bit = magnitude >> (split - 1 - done) & 1 == 1;
            let bit = coder.bit(bit, models[node].value() as u16);
            models[node].update(bit);
            low = low << 1 | u32::from(bit);
            node = 1 + usize::from(bit);
        }
        let rest = split.saturating_sub(2);
        low << rest | coder.raw(magnitude, rest)
    }

    #[inline(always)]
    fn update_averages(&mut self, magnitude: u32) {
        self.coded = self.coded.saturating_add(1);
        // A plain average at first, so that the start of a frame adapts quickly.
        let fastest_useful = self.coded.ilog2();
        for (average, shift) in self.averages.iter_mut().zip(AVERAGE_SHIFTS) {
            let shift = shift.min(fastest_useful);
            let target = u64::from(magnitude) << 16;
            *average = *average - (*average >> shift) + (target >> shift);
        }
    }
}

/// Approximately `4 * log2(average + 1/4)`, never negative.
#[inline(always)]
fn log2_quarters(average: u64) -> u32 {
    let scaled = average + (1 << 14);
    let log2 = scaled.ilog2();
    (4 * log2 + (scaled >> (log2 - 2) & 3) as u32).saturating_sub(4 * 16)
}

/// The probability of a 1, learned quickly at first and more slowly later.
///
/// The highest 22 bits hold the probability and the lowest 10 count the updates.
#[derive(Clone, Copy)]
pub struct Probability(u32);

impl Probability {
    pub const EVEN: Self = Self(1 << 31);
    const COUNT_MASK: u32 = (1 << 10) - 1;
    const MAX_COUNT: usize = 250;

    /// In units of 1/65536, and never close enough to certainty to make a surprise expensive.
    pub fn value(self) -> u32 {
        const MARGIN: u32 = 24;
        (self.0 >> 16).clamp(MARGIN, 65_536 - MARGIN)
    }

    #[inline(always)]
    pub fn update(&mut self, bit: bool) {
        const RATES: [u32; Probability::MAX_COUNT + 1] = {
            let mut rates = [0; Probability::MAX_COUNT + 1];
            let mut count = 0;
            while count < rates.len() {
                rates[count] = 65_536 * 10 / (count as u32 * 10 + 16);
                count += 1;
            }
            rates
        };
        let count = self.0 & Self::COUNT_MASK;
        let current = i64::from(self.0 >> 10);
        let target = if bit { (1 << 22) - 1 } else { 0 };
        let step = ((target - current) * i64::from(RATES[count as usize])) >> 16;
        let next = (current + step) as u32;
        self.0 = next << 10 | (count + 1).min(Self::MAX_COUNT as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::{RangeDecoder, RangeEncoder};

    fn round_trip(values: &[i32]) -> usize {
        let mut encoder = RangeEncoder::new(Vec::new());
        let mut model = ResidualModel::new();
        for &value in values {
            assert_eq!(model.code(&mut encoder, value), value);
        }
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        let mut model = ResidualModel::new();
        for &value in values {
            assert_eq!(model.code(&mut decoder, 0), value);
        }
        bytes.len()
    }

    #[test]
    fn extreme_values_survive() {
        let limit = 1 << 25;
        round_trip(&[0, limit, -limit, 0, 1, -1, limit - 1, 0, 0, 1 - limit]);
        round_trip(
            &(0..26)
                .flat_map(|i| [1 << i, -(1 << i), 0])
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn silence_is_nearly_free() {
        assert!(round_trip(&[0; 100_000]) < 200);
    }

    #[test]
    fn sudden_changes_in_level_survive() {
        let values: Vec<_> = (0..20_000)
            .map(|i: i32| (i * 7_919 % 201 - 100) << (i / 1_000 % 18))
            .collect();
        round_trip(&values);
    }
}
