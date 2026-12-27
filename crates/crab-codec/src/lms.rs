//! Second stage: long adaptive filters that adjust their weights after every sample.

use crate::settings::Filter;
use crate::simd::{Kernels, Weights};

/// Weights are in units of 2^-30, but only their highest 16 bits take part in predictions.
const WEIGHT_BITS: u32 = 30;
const SPARE_HISTORY: usize = 4096;

pub struct Lms {
    rate: i64,
    weights: Vec<Weights>,
    taps: usize,
    /// The latest inputs are at `start..start + taps`.
    history: Vec<i16>,
    start: usize,
    /// Sum of squares of the latest inputs.
    power: i64,
    prediction: i32,
}

impl Lms {
    pub fn new(filter: Filter) -> Self {
        let taps = usize::from(filter.taps);
        Self {
            rate: filter.rate.into(),
            weights: vec![Weights([0; 16]); taps / 16],
            taps,
            history: vec![0; taps + SPARE_HISTORY],
            start: 0,
            power: 0,
            prediction: 0,
        }
    }

    /// The prediction of the next input.
    #[inline(always)]
    pub fn prediction(&self) -> i32 {
        self.prediction
    }

    /// Learns from the `error` of the latest prediction, adds the actual `input` and predicts the
    /// next one.
    #[inline(always)]
    pub fn update(&mut self, kernels: impl Kernels, error: i32, input: i16) {
        const SHIFT: u32 = WEIGHT_BITS - 16;
        let taps = self.taps;
        let (factor, shift) = self.step(error);

        if self.start + taps == self.history.len() {
            self.history.copy_within(self.start.., 0);
            self.start = 0;
        }
        let oldest = i64::from(self.history[self.start]);
        let newest = i64::from(input);
        self.power += newest * newest - oldest * oldest;
        self.history[self.start + taps] = input;

        let inputs = &self.history[self.start..][..=taps];
        let sum = kernels.adapt(&mut self.weights, inputs, factor, shift);
        self.prediction = sum.wrapping_add(1 << (SHIFT - 1)) >> SHIFT;
        self.start += 1;
    }

    /// `rate * error / power`, as a factor of at most 15 bits and a right shift.
    #[inline(always)]
    fn step(&self, error: i32) -> (i32, u32) {
        const FRACTION: u32 = 16;
        // The inputs are limited as well, and the product has to fit.
        const MAX_ERROR: i32 = 0xFFFF;
        let error = i64::from(error.clamp(-MAX_ERROR, MAX_ERROR));
        let numerator = (self.rate * error) << (WEIGHT_BITS - 16 + FRACTION);
        // The constant keeps the step small while the history is still nearly empty.
        let step = numerator / (self.power + 64 * self.taps as i64);
        let excess = (64 - step.unsigned_abs().leading_zeros()).saturating_sub(15);
        let limit = i64::from(i16::MAX);
        let factor = (step >> excess.min(FRACTION)).clamp(-limit, limit);
        (factor as i32, FRACTION - excess.min(FRACTION))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::{self, Task};

    /// Filters a signal and returns the largest error in its last 1,000 samples.
    struct Run<F>(Filter, F);

    impl<F: Fn(usize) -> i16> Task for Run<F> {
        type Output = i32;

        #[inline(always)]
        fn run<K: Kernels>(self, kernels: K) -> i32 {
            let mut filter = Lms::new(self.0);
            let mut late_error = 0;
            for i in 0..20_000 {
                let input = self.1(i);
                let error = i32::from(input) - filter.prediction();
                filter.update(kernels, error, input);
                if i >= 19_000 {
                    late_error = late_error.max(error.abs());
                }
            }
            late_error
        }
    }

    #[test]
    fn learns_a_repeating_pattern() {
        let filter = Filter {
            taps: 32,
            rate: 1_311,
        };
        let error = simd::run(Run(filter, |i| ((i * i % 20) as i16 - 9) * 300));
        assert!(error < 30, "{error}");
    }

    #[test]
    fn extreme_input_does_not_overflow() {
        for period in [1, 2, 5, 64, 1_000] {
            let filter = Filter {
                taps: 1_024,
                rate: u16::MAX,
            };
            simd::run(Run(filter, |i| {
                if i / period % 2 == 0 {
                    i16::MIN
                } else {
                    i16::MAX
                }
            }));
        }
    }
}
