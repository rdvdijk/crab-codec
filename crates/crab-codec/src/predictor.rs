//! Combines the prediction stages of one channel.

use crate::filter::Filter;
use crate::least_squares::{LeastSquares, PREDICTION_BITS};
use crate::settings::Settings;
use crate::simd::Kernels;

pub struct Predictor {
    first: LeastSquares,
    cascade: Cascade,
    first_prediction: i64,
}

impl Predictor {
    pub fn new(settings: &Settings, other_is_ahead: bool) -> Self {
        Self {
            first: LeastSquares::new(other_is_ahead),
            cascade: Cascade::new(settings),
            first_prediction: 0,
        }
    }

    /// See [`LeastSquares::move_window`].
    pub fn move_window(&mut self) {
        self.first.move_window();
    }

    /// Predicts `own[at]`, in units of 1/256 of a sample step.
    #[inline(always)]
    pub fn predict(&mut self, own: &[i32], other: Option<&[i32]>, at: usize, limit: i64) -> i64 {
        let limit = limit << PREDICTION_BITS;
        self.first_prediction = self.first.predict(own, other, at).clamp(-limit, limit);
        self.first_prediction + self.cascade.predict()
    }

    #[inline(always)]
    pub fn update(&mut self, kernels: impl Kernels, own: &[i32], other: Option<&[i32]>, at: usize) {
        let sample = i64::from(own[at]) << PREDICTION_BITS;
        self.cascade.update(kernels, sample - self.first_prediction);
        self.first.update(own, other, at);
    }
}

/// Filters that each predict what the previous one left over.
struct Cascade {
    filters: Vec<Filter>,
    mix: Vec<f32>,
    combined: f32,
    /// At least 1.
    average_error: f32,
}

impl Cascade {
    fn new(settings: &Settings) -> Self {
        Self {
            filters: settings.filters.iter().copied().map(Filter::new).collect(),
            mix: vec![1.0; settings.filters.len()],
            combined: 0.0,
            average_error: 1.0,
        }
    }

    #[inline(always)]
    fn predict(&mut self) -> i64 {
        self.combined = 0.0;
        for (filter, mix) in self.filters.iter().zip(&self.mix) {
            self.combined += filter.prediction() * mix;
        }
        self.combined as i64
    }

    /// `actual` is what the first stage left over, in units of 1/256 of a sample step.
    #[inline(always)]
    fn update(&mut self, kernels: impl Kernels, actual: i64) {
        let actual = actual as f32;
        self.update_mix(actual - self.combined);
        let mut input = actual;
        for filter in &mut self.filters {
            let error = input - filter.prediction();
            filter.update(kernels, input);
            input = error;
        }
    }

    #[inline(always)]
    fn update_mix(&mut self, error: f32) {
        const RATE: f32 = 1.0 / 256.0;
        const AVERAGE_RATE: f32 = 1.0 / 512.0;
        let change = (error.abs() - self.average_error) * AVERAGE_RATE;
        self.average_error = (self.average_error + change).max(1.0);
        let mut power = self.average_error * self.average_error;
        for filter in &self.filters {
            power += filter.prediction() * filter.prediction();
        }
        let step = error * RATE / power;
        for (filter, mix) in self.filters.iter().zip(&mut self.mix) {
            *mix = (*mix + step * filter.prediction()).clamp(0.0, 2.0);
        }
    }
}
