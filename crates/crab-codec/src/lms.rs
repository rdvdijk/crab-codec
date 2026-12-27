//! Second stage: long adaptive filters that adjust their weights after every sample.

use crate::settings::Filter;

/// Weights are in units of 2^-30, but only their highest 16 bits take part in predictions.
const WEIGHT_BITS: u32 = 30;
const SPARE_HISTORY: usize = 4096;

pub struct Lms {
    rate: i64,
    weights: Vec<i32>,
    /// The latest inputs are at `start..start + weights.len()`.
    history: Vec<i16>,
    start: usize,
    /// Sum of squares of the latest inputs.
    power: i64,
}

impl Lms {
    pub fn new(filter: Filter) -> Self {
        let taps = usize::from(filter.taps);
        Self {
            rate: filter.rate.into(),
            weights: vec![0; taps],
            history: vec![0; taps + SPARE_HISTORY],
            start: 0,
            power: 0,
        }
    }

    pub fn predict(&self) -> i32 {
        let history = &self.history[self.start..][..self.weights.len()];
        let sum = self
            .weights
            .iter()
            .zip(history)
            .fold(0_i32, |sum, (&weight, &input)| {
                sum.wrapping_add((weight >> 16) * i32::from(input))
            });
        const SHIFT: u32 = WEIGHT_BITS - 16;
        sum.wrapping_add(1 << (SHIFT - 1)) >> SHIFT
    }

    /// Learns from the `error` of the latest prediction and adds the actual `input`.
    pub fn update(&mut self, error: i32, input: i16) {
        let taps = self.weights.len();
        let (factor, shift) = self.step(error);
        if factor != 0 {
            let rounding = (1 << shift) >> 1;
            let history = &self.history[self.start..][..taps];
            for (weight, &input) in self.weights.iter_mut().zip(history) {
                *weight = weight.wrapping_add((factor * i32::from(input) + rounding) >> shift);
            }
        }

        if self.start + taps == self.history.len() {
            self.history.copy_within(self.start.., 0);
            self.start = 0;
        }
        let oldest = i64::from(self.history[self.start]);
        let newest = i64::from(input);
        self.power += newest * newest - oldest * oldest;
        self.history[self.start + taps] = input;
        self.start += 1;
    }

    /// `rate * error / power`, as a factor of at most 15 bits and a right shift.
    fn step(&self, error: i32) -> (i32, u32) {
        const FRACTION: u32 = 16;
        let numerator = (self.rate * i64::from(error)) << (WEIGHT_BITS - 16 + FRACTION);
        // The constant keeps the step small while the history is still nearly empty.
        let step = numerator / (self.power + 64 * self.weights.len() as i64);
        let excess = (64 - step.unsigned_abs().leading_zeros()).saturating_sub(15);
        let limit = i64::from(i16::MAX);
        let factor = (step >> excess.min(FRACTION)).clamp(-limit, limit);
        (factor as i32, FRACTION - excess.min(FRACTION))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_a_repeating_pattern() {
        let mut filter = Lms::new(Filter {
            taps: 32,
            rate: 1_311,
        });
        let input = |i: usize| ((i * i % 20) as i16 - 9) * 300;
        let mut late_error = 0;
        for i in 0..20_000 {
            let error = i32::from(input(i)) - filter.predict();
            filter.update(error, input(i));
            if i >= 19_000 {
                late_error = late_error.max(error.abs());
            }
        }
        assert!(late_error < 30, "{late_error}");
    }

    #[test]
    fn extreme_input_does_not_overflow() {
        for period in [1, 2, 5, 64, 1_000] {
            let mut filter = Lms::new(Filter {
                taps: 1_024,
                rate: u16::MAX,
            });
            for i in 0..20_000 {
                let input = if i / period % 2 == 0 {
                    i16::MIN
                } else {
                    i16::MAX
                };
                let error = i32::from(input) - filter.predict();
                filter.update(error, input);
            }
        }
    }
}
