//! Learned probabilities of 16 symbols.

use crate::coder::Coder;
use crate::lanes::{F32s, Lanes};

pub const SYMBOLS: usize = 16;
/// All probabilities together, in the units of the tables.
const WHOLE: f32 = 32_768.0;
/// The least that the tables ever give to a symbol. Rounding takes less than that, so every
/// symbol keeps a probability.
const LEAST: f32 = 2.0;

/// The probability of each symbol together with all symbols before it.
#[derive(Clone, Copy)]
#[repr(align(64))]
pub struct Choice([F32s; 2]);

const fn numbers(first: f32, step: f32) -> [F32s; 2] {
    let mut numbers = [Lanes([first; 8]); 2];
    let mut i = 0;
    while i < SYMBOLS {
        numbers[i / 8].0[i % 8] = first + step * i as f32;
        i += 1;
    }
    numbers
}

impl Choice {
    pub const EVEN: Self = Self(numbers(WHOLE / 16.0, WHOLE / 16.0));

    /// Learns that `symbol` occurred, for the `count`th time that this table is used.
    #[inline(always)]
    fn update(&mut self, symbol: usize, count: u16) {
        const INDEX: [F32s; 2] = numbers(0.0, 1.0);
        const BEFORE: [F32s; 2] = numbers(LEAST, LEAST);
        const AFTER: [F32s; 2] = numbers(WHOLE - 15.0 * LEAST, LEAST);
        let rate = F32s::all(10.0 / (10.0 * f32::from(count) + 16.0));
        let symbol = symbol as f32;
        for part in 0..2 {
            let target = Lanes(std::array::from_fn(|i| {
                if INDEX[part].0[i] < symbol {
                    BEFORE[part].0[i]
                } else {
                    AFTER[part].0[i]
                }
            }));
            self.0[part] = self.0[part] + (target - self.0[part]) * rate;
        }
    }
}

/// A table and how often it was used, up to a limit that keeps it learning.
#[derive(Clone, Copy)]
pub struct Learner {
    choice: Choice,
    count: u16,
}

impl Learner {
    pub const NEW: Self = Self {
        choice: Choice::EVEN,
        count: 0,
    };

    /// Starts with a geometric distribution, where each symbol is less likely than the one before it
    /// by the same factor. This saves most of the cost of learning in every frame.
    pub fn expecting(mean: f32) -> Self {
        /// As if it had already seen this many symbols.
        const COUNT: u16 = 60;
        let factor = mean / (mean + 1.0);
        let mut larger = 1.0;
        let mut choice = Choice::EVEN;
        for i in 0..SYMBOLS {
            larger = if i < SYMBOLS - 1 {
                larger * factor
            } else {
                0.0
            };
            choice.0[i / 8].0[i % 8] =
                (1.0 - larger) * (WHOLE - 16.0 * LEAST) + LEAST * (i + 1) as f32;
        }
        Self {
            choice,
            count: COUNT,
        }
    }

    #[inline(always)]
    fn update(&mut self, symbol: usize, max_count: u16) {
        self.choice.update(symbol, self.count);
        self.count = (self.count + 1).min(max_count);
    }
}

/// Codes a symbol with the average of two tables, which then learn from it.
#[inline(always)]
pub fn code(
    coder: &mut impl Coder,
    symbol: usize,
    [a, b]: [&mut Learner; 2],
    max_counts: [u16; 2],
) -> usize {
    let mut ends = [0; SYMBOLS];
    for part in 0..2 {
        let average = (a.choice.0[part] + b.choice.0[part]) * F32s::all(0.5);
        for i in 0..8 {
            ends[part * 8 + i] = round(average.0[i]);
        }
    }
    let symbol = coder.symbol(symbol, &ends);
    a.update(symbol, max_counts[0]);
    b.update(symbol, max_counts[1]);
    symbol
}

/// The nearest whole number, or the even one of two. Much faster than a cast, because the compiler
/// has no vector instruction with the same limits.
#[inline(always)]
fn round(value: f32) -> u16 {
    /// Pushes the fraction out of the number, so that its lowest bits are the whole part.
    const SHIFT: f32 = (1 << 23) as f32;
    (value + SHIFT).to_bits() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::RangeEncoder;

    /// Stands in for a coder, to see the tables.
    struct Check(usize);

    impl Coder for Check {
        const DECODES: bool = false;

        fn bit(&mut self, bit: bool, _: u16) -> bool {
            bit
        }

        fn raw(&mut self, value: u32, _: u32) -> u32 {
            value
        }

        fn symbol(&mut self, symbol: usize, ends: &[u16; SYMBOLS]) -> usize {
            assert!(ends[0] > 0 && ends[15] == 1 << 15, "{ends:?}");
            assert!(ends.is_sorted_by(|a, b| a < b), "{ends:?}");
            self.0 += 1;
            symbol
        }
    }

    #[test]
    fn every_symbol_always_stays_possible() {
        let mut check = Check(0);
        for max_count in [1, 30, 700] {
            let (mut a, mut b) = (Learner::NEW, Learner::NEW);
            for i in 0..200_000 {
                let symbol = [i / 9_000 % 16, i * i % 16, 0, 15][i / 50_000];
                code(&mut check, symbol, [&mut a, &mut b], [max_count, 250]);
            }
        }
        for mean in [0.0, 0.01, 1.0, 1e3, 1e9] {
            let (mut a, mut b) = (Learner::expecting(mean), Learner::expecting(mean));
            code(&mut check, 3, [&mut a, &mut b], [700, 700]);
        }
        assert_eq!(check.0, 600_005);
    }

    #[test]
    fn learns_which_symbols_are_likely() {
        let mut encoder = RangeEncoder::new(Vec::new());
        let (mut a, mut b) = (Learner::NEW, Learner::NEW);
        for i in 0..16_000 {
            code(&mut encoder, 4 + i % 2, [&mut a, &mut b], [700, 700]);
        }
        let bytes = encoder.finish().len();
        assert!((2_000..2_100).contains(&bytes), "{bytes}");
    }
}
