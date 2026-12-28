//! Samples that are predicted by what the encoder and decoder both learn from earlier ones.

use crate::coder::Coder;
use crate::least_squares::{MAX_BLOCK, PREDICTION_BITS};
use crate::predictor::Predictor;
use crate::residual::ResidualModel;
use crate::settings::Adaptive;
use crate::simd::{Kernels, Task};

pub use crate::least_squares::PADDING;

/// Samples per channel that are coded at a time. The predictors need no more than
/// [`PADDING`] earlier ones.
pub const WINDOW: usize = 4096;
const _: () = assert!(WINDOW.is_multiple_of(MAX_BLOCK));

pub type State = (Predictor, ResidualModel);

pub fn states(settings: &Adaptive, channels: usize) -> Vec<State> {
    let predictor = |channel| Predictor::new(settings, channels == 2, channel == 1);
    let state = |channel| (predictor(channel), ResidualModel::new());
    (0..channels).map(state).collect()
}

/// Codes the new samples in one window, or in two that are predicted from each other.
///
/// Each window starts with [`PADDING`] samples from before it, and has at most [`WINDOW`] new ones.
/// The encoder leaves the samples as they are and the decoder fills them in.
pub struct CodeWindows<'a, C> {
    pub coder: &'a mut C,
    pub windows: &'a mut [Vec<i32>],
    pub states: &'a mut [State],
    /// Samples are in `-limit..limit`.
    pub limit: i64,
}

impl<C: Coder> Task for CodeWindows<'_, C> {
    type Output = ();

    #[inline(always)]
    fn run<K: Kernels>(self, kernels: K) {
        let Self {
            coder,
            windows,
            states,
            limit,
        } = self;
        for at in PADDING..windows[0].len() {
            for i in 0..states.len() {
                let other_error = states.get(1 - i).map(|(other, _)| other.first_error());
                let (predictor, residuals) = &mut states[i];
                let [first, rest @ ..] = &mut windows[..] else {
                    return;
                };
                let (own, other) = match rest.first_mut() {
                    None => (first, None),
                    Some(second) if i == 0 => (first, Some(&*second)),
                    Some(second) => (second, Some(&*first)),
                };
                let other = other.map(Vec::as_slice);
                let prediction = predictor.predict(own, other, other_error, at, limit);
                // Rounded up, because the residual model expects as many errors of -1 as of 0.
                let rounded = (prediction + (1 << PREDICTION_BITS) - 1) >> PREDICTION_BITS;
                let prediction = rounded.clamp(-limit, limit - 1) as i32;
                let residual = residuals.code(coder, own[at].wrapping_sub(prediction));
                // Damaged input can give impossible samples, which must not overflow later sums.
                let sample = i64::from(prediction.wrapping_add(residual));
                own[at] = sample.clamp(-limit, limit - 1) as i32;
                predictor.update(kernels, own, other, at);
            }
        }
        for (predictor, _) in states {
            predictor.move_window();
        }
    }
}
