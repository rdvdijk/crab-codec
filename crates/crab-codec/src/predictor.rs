//! Combines the prediction stages of one channel.

use crate::least_squares::{LeastSquares, PADDING, PREDICTION_BITS};
use crate::lms::Lms;
use crate::settings::Settings;
use crate::simd::{Kernels, Task};

const MIX_BITS: u32 = 16;

pub struct Predictor {
    first: LeastSquares,
    cascade: Cascade,
    first_prediction: i64,
}

impl Predictor {
    pub fn new(settings: &Settings, other_is_ahead: bool, scale: u32) -> Self {
        Self {
            first: LeastSquares::new(other_is_ahead),
            cascade: Cascade::new(settings, scale),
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
    filters: Vec<Lms>,
    predictions: Vec<i32>,
    mix: Vec<i32>,
    /// Right shift that brings typical values from 1/256 sample steps to about 8 bits.
    scale: u32,
    combined: i64,
    average_error: i64,
}

impl Cascade {
    fn new(settings: &Settings, scale: u32) -> Self {
        let count = settings.filters.len();
        Self {
            filters: settings.filters.iter().copied().map(Lms::new).collect(),
            predictions: vec![0; count],
            mix: vec![1 << MIX_BITS; count],
            scale,
            combined: 0,
            average_error: 0,
        }
    }

    #[inline(always)]
    fn predict(&mut self) -> i64 {
        self.combined = 0;
        for ((filter, prediction), &mix) in self
            .filters
            .iter()
            .zip(&mut self.predictions)
            .zip(&self.mix)
        {
            *prediction = filter.prediction();
            self.combined += i64::from(*prediction) * i64::from(mix);
        }
        self.combined >>= MIX_BITS;
        self.combined << self.scale
    }

    /// `actual` is what the first stage left over, in units of 1/256 of a sample step.
    #[inline(always)]
    fn update(&mut self, kernels: impl Kernels, actual: i64) {
        // A click in quiet audio can be far larger than the scale allows for.
        const LIMIT: i64 = 1 << 30;
        let actual = (actual >> self.scale).clamp(-LIMIT, LIMIT) as i32;
        self.update_mix(i64::from(actual) - self.combined);

        let mut input = actual;
        for (filter, &prediction) in self.filters.iter_mut().zip(&self.predictions) {
            let error = input - prediction;
            filter.update(kernels, error, saturate(input));
            input = error;
        }
    }

    #[inline(always)]
    fn update_mix(&mut self, error: i64) {
        const RATE_SHIFT: u32 = 8;
        const FRACTION: u32 = 14;
        self.average_error += ((error.abs() << 8) - self.average_error) >> 9;
        let average = self.average_error >> 8;
        let power: i64 = self
            .predictions
            .iter()
            .map(|&p| i64::from(p) * i64::from(p))
            .sum();
        let step = (error << (MIX_BITS + FRACTION - RATE_SHIFT)) / (power + average * average + 1);
        for (mix, &prediction) in self.mix.iter_mut().zip(&self.predictions) {
            let change = step.saturating_mul(i64::from(prediction)) >> FRACTION;
            *mix = (i64::from(*mix) + change).clamp(0, 2 << MIX_BITS) as i32;
        }
    }
}

fn saturate(value: i32) -> i16 {
    value.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

/// Finds the scale at which the cascade works best, by running only the first stage.
pub struct ScaleChooser {
    first: LeastSquares,
    total_error: u64,
    samples: u64,
}

impl ScaleChooser {
    pub fn new(other_is_ahead: bool) -> Self {
        Self {
            first: LeastSquares::new(other_is_ahead),
            total_error: 0,
            samples: 0,
        }
    }

    /// See [`LeastSquares::move_window`].
    pub fn move_window(&mut self) {
        self.first.move_window();
    }

    pub fn scale(&self) -> u8 {
        // The filters keep 16 bits. The rest is headroom, because loud passages that exceed the
        // range cost more than the rounding of quiet ones.
        const TARGET_BITS: u32 = 7;
        let mean = self.total_error / self.samples.max(1);
        (64 - mean.leading_zeros()).saturating_sub(TARGET_BITS + 1) as u8
    }
}

/// Shows samples to a [`ScaleChooser`].
pub struct MeasureErrors<'a> {
    pub chooser: &'a mut ScaleChooser,
    pub own: &'a [i32],
    pub other: Option<&'a [i32]>,
    pub limit: i64,
}

impl Task for MeasureErrors<'_> {
    type Output = ();

    #[inline(always)]
    fn run<K: Kernels>(self, _: K) {
        let Self { own, other, .. } = self;
        let limit = self.limit << PREDICTION_BITS;
        let first = &mut self.chooser.first;
        let mut total = 0;
        for at in PADDING..own.len() {
            let prediction = first.predict(own, other, at).clamp(-limit, limit);
            total += ((i64::from(own[at]) << PREDICTION_BITS) - prediction).unsigned_abs();
            first.update(own, other, at);
        }
        self.chooser.total_error += total;
        self.chooser.samples += (own.len() - PADDING) as u64;
    }
}
