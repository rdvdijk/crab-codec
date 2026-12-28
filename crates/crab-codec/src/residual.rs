//! Adaptive model for the prediction errors.
//!
//! Each error is numbered from small to large, and split into a quotient and low bits by a power of
//! two that follows the recent magnitudes. The quotient is coded with learned probabilities. The
//! low bits are practically random.

use crate::choice::{self, Learner, SYMBOLS};
use crate::coder::Coder;

const LEVELS: usize = 24;
const CONTEXTS: usize = LEVELS * 8;
/// Stands for all larger quotients too.
const LAST: u32 = SYMBOLS as u32 - 1;

/// Averages of the recent magnitudes, in units of 1/65536, from fast to slow.
const AVERAGE_SHIFTS: [u32; 4] = [2, 4, 6, 9];

pub struct ResidualModel {
    averages: [u64; 4],
    coded: u32,
    quotient: [Vec<Learner>; 2],
    /// Large quotients are rare, so one table learns quickly and the other one accurately.
    large_quotient: [Learner; 2],
}

impl ResidualModel {
    pub fn new() -> Self {
        let contexts = (0..CONTEXTS).map(|context| {
            // The middle of the range of averages that belong to the level, times 1.75. The factor
            // is 2 because of the sign, less what rounding the quotient down takes.
            let level = context / 8;
            let middle = (1 << (level / 4)) as f32 * (4.5 + (level % 4) as f32) / 16.0;
            Learner::expecting(middle * 1.75)
        });
        let contexts: Vec<_> = contexts.collect();
        Self {
            averages: [0; 4],
            coded: 0,
            quotient: [contexts.clone(), contexts],
            large_quotient: [Learner::NEW; 2],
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
            level(fast, 4, 2, LEVELS as u32) * 8 + level(slowest, 2, 2, 8),
            level(slow, 4, 2, LEVELS as u32) * 8 + level(fastest, 1, 3, 8),
        ];

        // Pairs 0 with -1, 1 with -2 and so on, so that the sign is usually an even chance. It is
        // the lowest bit, which is coded with learned probabilities if the audio is very quiet.
        let number = (value << 1 ^ value >> 31) as u32;
        let quotient = self.code_quotient(coder, number >> split, contexts);
        let number = quotient << split | coder.raw(number, split);
        let magnitude = number >> 1;
        self.update_averages(magnitude);
        (magnitude ^ (number & 1).wrapping_neg()) as i32
    }

    #[inline(always)]
    fn code_quotient(&mut self, coder: &mut impl Coder, value: u32, contexts: [usize; 2]) -> u32 {
        const MAX_COUNT: u16 = 700;
        let [a, b] = &mut self.quotient;
        let learners = [&mut a[contexts[0]], &mut b[contexts[1]]];
        let symbol = value.min(LAST) as usize;
        let quotient = choice::code(coder, symbol, learners, [MAX_COUNT; 2]) as u32;
        if quotient < LAST {
            return quotient;
        }

        let more = value.wrapping_sub(LAST);
        let symbol = more.min(LAST) as usize;
        let more = choice::code(coder, symbol, self.large_quotient.each_mut(), [30, 250]) as u32;
        if more < LAST {
            return LAST + more;
        }
        let extra = value.wrapping_sub(2 * LAST);
        let bits = coder.raw(32 - extra.leading_zeros(), 5);
        (2 * LAST).wrapping_add(coder.raw(extra, bits))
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
