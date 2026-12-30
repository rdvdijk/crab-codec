//! Second stage: long adaptive filters that adjust their weights after every sample.

use crate::settings;
use crate::simd::{Kernels, Weights};

/// Larger predictions are replaced by 0, so that all numbers stay finite. They only occur when loud
/// clicks interrupt near silence.
const MAX_PREDICTION: f32 = 4_294_967_296.0;
/// Added to the power for each tap, to keep the steps small while the history is nearly empty.
const POWER_PER_TAP: f64 = 65_536.0;
/// The filter learns no more from an error than from one of this many times the average.
const LARGEST_ERROR: f32 = 4.0;
const SQUARE_RATE: f32 = 1.0 / 512.0;
const LEAST_SQUARE: f32 = 4_096.0;
const SPARE_HISTORY: usize = 4096;

/// All its inputs and predictions are whole numbers. This keeps every other number far above the
/// size where some programs make the processor round to 0.
pub struct Filter {
    rate: f32,
    /// Added to the power of the inputs.
    least_power: f64,
    own: Weighted,
    /// For inputs from the other channel.
    other: Option<Weighted>,
    /// Average of the squared errors.
    square: f32,
    /// What the filter still has to learn from the previous error.
    step: f32,
    prediction: f32,
}

impl Filter {
    pub fn new(filter: settings::Filter, has_other: bool) -> Self {
        let other_taps = if has_other { filter.other_taps } else { 0 };
        let taps = u32::from(filter.taps) + u32::from(other_taps);
        Self {
            rate: f32::from(filter.rate) / 65_536.0,
            least_power: POWER_PER_TAP * f64::from(taps),
            own: Weighted::new(filter.taps),
            other: (other_taps > 0).then(|| Weighted::new(other_taps)),
            square: LEAST_SQUARE,
            step: 0.0,
            prediction: 0.0,
        }
    }

    /// The result of the last [`Filter::predict`].
    #[inline(always)]
    pub fn prediction(&self) -> f32 {
        self.prediction
    }

    /// Predicts the next input. `other` is the newest input from the other channel.
    #[inline(always)]
    pub fn predict(&mut self, other: Option<f32>) {
        let mut sum = self.own.sum;
        if let (Some(weighted), Some(input)) = (&mut self.other, other) {
            weighted.push(input);
            sum += weighted.sum;
        }
        self.prediction = if sum.abs() <= MAX_PREDICTION {
            sum.trunc()
        } else {
            0.0
        };
    }

    /// Adds an input, and returns what the prediction left over of it.
    ///
    /// The weights learn from the error before this one. Otherwise, the processor could not start
    /// on the long sums before the error is known, and would mostly wait.
    #[inline(always)]
    pub fn update(&mut self, kernels: impl Kernels, input: f32) -> f32 {
        let error = input - self.prediction;
        let step = self.step;
        let mut power = self.least_power + self.own.power;
        if let Some(other) = &mut self.other {
            power += other.power;
            other.adapt(kernels, step);
        }
        // A few very large errors would undo much of what the filter has learned.
        let limit = LARGEST_ERROR * self.square.sqrt();
        self.square += (error * error + LEAST_SQUARE - self.square) * SQUARE_RATE;
        self.step = self.rate * error.clamp(-limit, limit) / power as f32;
        self.own.adapt(kernels, step);
        self.own.push(input);
        error
    }
}

/// Recent inputs from one channel with their weights.
struct Weighted {
    taps: usize,
    weights: Vec<Weights>,
    /// The latest inputs are at `start + 1..=start + taps`, with an older one before them and a 0
    /// after them.
    history: Vec<f32>,
    start: usize,
    /// Sum of squares of the latest inputs. Exact enough in 64 bits to be updated forever.
    power: f64,
    /// The weights times the latest inputs. After [`Weighted::adapt`], the newest one is missing.
    sum: f32,
}

impl Weighted {
    fn new(taps: u16) -> Self {
        let taps = usize::from(taps);
        Self {
            taps,
            weights: vec![Weights([0.0; 16]); taps / 16],
            history: vec![0.0; taps + 2 + SPARE_HISTORY],
            start: 0,
            power: 0.0,
            sum: 0.0,
        }
    }

    /// Changes the weights by `step` times the inputs before the latest, and makes room for a new
    /// input.
    #[inline(always)]
    fn adapt(&mut self, kernels: impl Kernels, step: f32) {
        let taps = self.taps;
        if self.start + taps + 2 == self.history.len() {
            self.history.copy_within(self.start.., 0);
            self.start = 0;
            self.history[taps + 1..].fill(0.0);
        }
        let history = &self.history[self.start..][..taps + 2];
        self.sum = kernels.adapt(&mut self.weights, history, step);
        self.start += 1;
    }

    /// Must be called once after each [`Weighted::adapt`].
    #[inline(always)]
    fn push(&mut self, input: f32) {
        let history = &mut self.history[self.start..][..=self.taps];
        let (oldest, newest) = (f64::from(history[0]), f64::from(input));
        self.power = (self.power + (newest * newest - oldest * oldest)).max(0.0);
        history[self.taps] = input;
        self.sum += self.weights[self.taps / 16 - 1].0[15] * input;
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
                self.0.predict(Some(input));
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
            other_taps: 0,
            rate: 1_311,
        };
        let mut filter = Filter::new(settings, true);
        let error = simd::run(Run(&mut filter, |i| ((i * i % 20) as f32 - 9.0) * 76_800.0));
        assert!(error < 7_680.0, "{error}");
    }

    #[test]
    fn extreme_input_gives_limited_predictions() {
        for period in [1, 2, 5, 64, 1_000] {
            for taps in [16, 1_024] {
                let settings = settings::Filter {
                    taps,
                    other_taps: taps,
                    rate: u16::MAX,
                };
                let limit = (1_u64 << 36) as f32;
                let mut filter = Filter::new(settings, true);
                simd::run(Run(&mut filter, |i| {
                    if i / period % 2 == 0 { limit } else { -limit }
                }));
            }
        }
    }
}
