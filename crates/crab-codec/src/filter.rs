//! Second stage: long adaptive filters that adjust their weights after every sample.

use crate::settings;
use crate::simd::{Kernels, Weights};

/// Larger predictions are replaced by 0, so that all numbers stay finite. They only occur when loud
/// clicks interrupt near silence.
const MAX_PREDICTION: f32 = 4_294_967_296.0;
/// Added to the power for each tap, to keep the steps small while the history is nearly empty.
const POWER_PER_TAP: f64 = 65_536.0;
const SPARE_HISTORY: usize = 4096;

/// All its inputs and predictions are whole numbers. This keeps every other number far above the
/// size where some programs make the processor round to 0.
pub struct Filter {
    rate: f32,
    taps: usize,
    weights: Vec<Weights>,
    /// The latest inputs are at `start + 1..=start + taps`, with an older one before them and a 0
    /// after them.
    history: Vec<f32>,
    start: usize,
    /// Sum of squares of the latest inputs. Exact enough in 64 bits to be updated forever.
    power: f64,
    /// What the filter still has to learn from the previous error.
    step: f32,
    prediction: f32,
}

impl Filter {
    pub fn new(filter: settings::Filter) -> Self {
        let taps = usize::from(filter.taps);
        Self {
            rate: f32::from(filter.rate) / 65_536.0,
            taps,
            weights: vec![Weights([0.0; 16]); taps / 16],
            history: vec![0.0; taps + 2 + SPARE_HISTORY],
            start: 0,
            power: 0.0,
            step: 0.0,
            prediction: 0.0,
        }
    }

    /// The prediction of the next input.
    #[inline(always)]
    pub fn prediction(&self) -> f32 {
        self.prediction
    }

    /// Adds an input and predicts the next one.
    ///
    /// The weights learn from the error before this one. Otherwise, the processor could not start
    /// on the long sum before the error is known, and would mostly wait.
    #[inline(always)]
    pub fn update(&mut self, kernels: impl Kernels, input: f32) {
        let taps = self.taps;
        let error = input - self.prediction;
        let step = self.step;
        self.step = self.rate * error / (self.power + POWER_PER_TAP * taps as f64) as f32;

        if self.start + taps + 2 == self.history.len() {
            self.history.copy_within(self.start.., 0);
            self.start = 0;
            self.history[taps + 1..].fill(0.0);
        }
        let history = &mut self.history[self.start..][..taps + 2];
        let sum = kernels.adapt(&mut self.weights, history, step);
        let (oldest, newest) = (f64::from(history[1]), f64::from(input));
        self.power = (self.power + (newest * newest - oldest * oldest)).max(0.0);
        history[taps + 1] = input;
        self.start += 1;

        let newest_weight = self.weights[taps / 16 - 1].0[15];
        let prediction = sum + newest_weight * input;
        self.prediction = if prediction.abs() <= MAX_PREDICTION {
            prediction.trunc()
        } else {
            0.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::{self, Task};

    /// Filters a signal and returns the largest error in its last 1,000 samples.
    struct Run<'a, F>(&'a mut Filter, F);

    impl<F: Fn(usize) -> f32> Task for Run<'_, F> {
        type Output = f32;

        #[inline(always)]
        fn run<K: Kernels>(self, kernels: K) -> f32 {
            let mut late_error = 0.0_f32;
            for i in 0..20_000 {
                let input = self.1(i);
                let prediction = self.0.prediction();
                assert!(prediction.abs() <= MAX_PREDICTION && prediction.fract() == 0.0);
                if i >= 19_000 {
                    late_error = late_error.max((input - prediction).abs());
                }
                self.0.update(kernels, input);
            }
            late_error
        }
    }

    #[test]
    fn learns_a_repeating_pattern() {
        let settings = settings::Filter {
            taps: 32,
            rate: 1_311,
        };
        let mut filter = Filter::new(settings);
        let error = simd::run(Run(&mut filter, |i| ((i * i % 20) as f32 - 9.0) * 76_800.0));
        assert!(error < 7_680.0, "{error}");
    }

    #[test]
    fn extreme_input_gives_limited_predictions() {
        for period in [1, 2, 5, 64, 1_000] {
            for taps in [16, 1_024] {
                let settings = settings::Filter {
                    taps,
                    rate: u16::MAX,
                };
                let limit = (1_u64 << 36) as f32;
                let mut filter = Filter::new(settings);
                simd::run(Run(&mut filter, |i| {
                    if i / period % 2 == 0 { limit } else { -limit }
                }));
            }
        }
    }
}
