//! First stage: linear prediction from recent samples of both channels of a pair.
//!
//! After each block, the coefficients are solved again for the least squared error over the recent
//! past. The decoder has the same past, so the coefficients are not stored.

/// Samples of the predicted channel that are used.
pub const OWN: usize = 16;
/// Samples of the other channel that are used.
pub const OTHER: usize = 8;
/// Zeros that must precede the first sample of each channel.
pub const PADDING: usize = OWN + 1;

const INPUTS: usize = OWN + OTHER;
/// The coefficients are solved again after this many samples.
pub const BLOCK: usize = 64;
/// Older blocks lose 1/8 of their weight with every new block.
const FORGET_SHIFT: u32 = 3;
const COEFFICIENT_BITS: u32 = 24;

/// Predictions are in units of 1/256 of a sample step.
pub const PREDICTION_BITS: u32 = 8;

pub struct LeastSquares {
    /// Covariances of the inputs, with the sample to predict as the last row and column.
    own: [[i64; OWN + 1]; OWN + 1],
    cross: [[i64; OTHER]; OWN + 1],
    other: [[i64; OTHER]; OTHER],
    coefficients: [i32; INPUTS],
    /// 1 if the current sample of the other channel is already known.
    ahead: usize,
    block_start: usize,
    /// Samples before the current window.
    earlier: usize,
}

impl LeastSquares {
    pub fn new(other_is_ahead: bool) -> Self {
        Self {
            own: [[0; OWN + 1]; OWN + 1],
            cross: [[0; OTHER]; OWN + 1],
            other: [[0; OTHER]; OTHER],
            coefficients: [0; INPUTS],
            ahead: usize::from(other_is_ahead),
            block_start: PADDING,
            earlier: 0,
        }
    }

    /// Must be called when the last [`PADDING`] samples were moved to the start of the slices, to
    /// make room for new ones. The slices must have held whole blocks.
    pub fn move_window(&mut self) {
        self.earlier += self.block_start - PADDING;
        self.block_start = PADDING;
    }

    /// Predicts `own[at]` from the samples before it.
    #[inline(always)]
    pub fn predict(&self, own: &[i32], other: Option<&[i32]>, at: usize) -> i64 {
        let (for_own, for_other) = self.coefficients.split_at(OWN);
        let mut sum = dot(for_own, &own[at - OWN..at]);
        if let Some(other) = other {
            let end = at + self.ahead;
            sum += dot(for_other, &other[end - OTHER..end]);
        }
        sum >> (COEFFICIENT_BITS - PREDICTION_BITS)
    }

    /// Must be called after each sample, once `own[at]` is known.
    #[inline(always)]
    pub fn update(&mut self, own: &[i32], other: Option<&[i32]>, at: usize) {
        let end = at + 1;
        let position = self.earlier + end - PADDING;
        // Short blocks at first, so that prediction starts early in the frame.
        if position.is_multiple_of(BLOCK) || matches!(position, 16 | 32) {
            self.add_block(own, other, self.block_start, end);
            self.solve(other.is_some());
            self.block_start = end;
        }
    }

    #[inline(always)]
    fn add_block(&mut self, own: &[i32], other: Option<&[i32]>, start: usize, end: usize) {
        let own = Lagged::new(own, OWN, start, end);
        accumulate(&mut self.own, own, own);
        if let Some(other) = other {
            let other = Lagged::new(other, OTHER - self.ahead, start, end);
            accumulate(&mut self.cross, own, other);
            accumulate(&mut self.other, other, other);
        }
    }

    #[inline(always)]
    fn solve(&mut self, stereo: bool) {
        let inputs = if stereo { INPUTS } else { OWN };
        let mut matrix = [[0; INPUTS]; INPUTS];
        let mut target = [0; INPUTS];
        for row in 0..OWN {
            matrix[row][..=row].copy_from_slice(&self.own[row][..=row]);
            target[row] = self.own[OWN][row];
        }
        for row in 0..inputs - OWN {
            for (element, cross) in matrix[OWN + row].iter_mut().zip(&self.cross[..OWN]) {
                *element = cross[row];
            }
            matrix[OWN + row][OWN..=OWN + row].copy_from_slice(&self.other[row][..=row]);
            target[OWN + row] = self.cross[OWN][row];
        }
        let energy = self.own[OWN][OWN];
        if let Some(solution) = solve(&matrix, &target, energy, inputs) {
            self.coefficients = solution;
        }
    }
}

#[inline(always)]
fn dot(coefficients: &[i32], samples: &[i32]) -> i64 {
    coefficients
        .iter()
        .zip(samples)
        .map(|(&c, &s)| i64::from(c) * i64::from(s))
        .sum()
}

/// A channel as a series of inputs: input `i` at time `t` is `samples[t - lag + i]`.
#[derive(Clone, Copy)]
struct Lagged<'a> {
    samples: &'a [i32],
    lag: usize,
    start: usize,
    end: usize,
}

impl<'a> Lagged<'a> {
    fn new(samples: &'a [i32], lag: usize, start: usize, end: usize) -> Self {
        Self {
            samples,
            lag,
            start,
            end,
        }
    }

    fn block(&self, input: usize) -> &'a [i32] {
        &self.samples[self.start + input - self.lag..self.end + input - self.lag]
    }

    fn at(&self, time: usize, input: usize) -> i64 {
        i64::from(self.samples[time + input - self.lag])
    }
}

/// Ages `sums` and adds the products of all pairs of inputs over the block.
///
/// Inputs `(i, j)` see the same products as `(i + 1, j + 1)`, one sample later. Only the last row
/// and column need a full sum; the others follow by exchanging one product at each end.
#[inline(always)]
fn accumulate<const ROWS: usize, const COLUMNS: usize>(
    sums: &mut [[i64; COLUMNS]; ROWS],
    rows: Lagged,
    columns: Lagged,
) {
    let mut block = [[0; COLUMNS]; ROWS];
    for row in (0..ROWS).rev() {
        for column in (0..COLUMNS).rev() {
            block[row][column] = if row == ROWS - 1 || column == COLUMNS - 1 {
                dot(rows.block(row), columns.block(column))
            } else {
                let product = |time| rows.at(time, row + 1) * columns.at(time, column + 1);
                block[row + 1][column + 1] + product(rows.start - 1) - product(rows.end - 1)
            };
        }
    }
    for (sums, block) in sums.iter_mut().zip(&block) {
        for (sum, block) in sums.iter_mut().zip(block) {
            *sum += block - (*sum >> FORGET_SHIFT);
        }
    }
}

/// Solves `matrix * x = target` by Cholesky decomposition, using the lower triangle of `matrix`.
///
/// `energy` is the sum of squares of the predicted samples.
#[inline(always)]
fn solve(
    matrix: &[[i64; INPUTS]; INPUTS],
    target: &[i64; INPUTS],
    energy: i64,
    inputs: usize,
) -> Option<[i32; INPUTS]> {
    /// Every sum of products below is at most the largest diagonal element, which gets this size,
    /// so that the square roots fit in 32 bits.
    const SCALE_BITS: u32 = 60;
    /// Added to the diagonal, for inputs that are silent or depend on each other. The part that
    /// depends on the energy outweighs the rounding errors of the decomposition.
    const REGULARIZATION: i64 = 512;
    const REGULARIZATION_SHIFT: u32 = 20;

    let largest = (0..inputs).map(|i| matrix[i][i]).max()?.max(energy);
    let regularization = REGULARIZATION + (largest >> REGULARIZATION_SHIFT);
    let bits = (largest + regularization).ilog2();
    // The shift is even, because the square roots are scaled by half of it.
    let up = SCALE_BITS.saturating_sub(bits) & !1;
    let down = bits.saturating_sub(SCALE_BITS).next_multiple_of(2);
    let scale = |value: i64| (value >> down) << up;

    let mut lower = [[0; INPUTS]; INPUTS];
    let mut inverse = [Inverse::default(); INPUTS];
    let mut solution = [0; INPUTS];
    for row in 0..inputs {
        for column in 0..row {
            let sum = wrapping_dot(&lower[row][..column], &lower[column][..column]);
            let rest = scale(matrix[row][column]).wrapping_sub(sum);
            lower[row][column] = inverse[column].divide(rest.into());
        }
        let known = &lower[row][..row];
        let square =
            scale(matrix[row][row] + regularization).wrapping_sub(wrapping_dot(known, known));
        let root = u64::try_from(square).ok()?.isqrt() as i64;
        if root == 0 {
            return None;
        }
        inverse[row] = Inverse::new(root);
        let rest = scale(target[row]).wrapping_sub(wrapping_dot(known, &solution[..row]));
        solution[row] = inverse[row].divide(rest.into());
    }
    for row in (0..inputs).rev() {
        let mut rest = i128::from(solution[row]) << COEFFICIENT_BITS;
        for below in row + 1..inputs {
            rest -= i128::from(i64::from(lower[below][row]) * i64::from(solution[below]));
        }
        solution[row] = inverse[row].divide(rest);
    }
    Some(solution)
}

/// Rounding errors can make a nearly singular matrix overflow, which must not stop the decoder.
#[inline(always)]
fn wrapping_dot(a: &[i32], b: &[i32]) -> i64 {
    a.iter().zip(b).fold(0, |sum: i64, (&a, &b)| {
        sum.wrapping_add(i64::from(a) * i64::from(b))
    })
}

/// Divides by the same number repeatedly without slow divisions.
#[derive(Clone, Copy, Default)]
struct Inverse {
    reciprocal: i64,
    shift: u32,
}

impl Inverse {
    /// The divisor must be positive and less than 2^32.
    fn new(divisor: i64) -> Self {
        let shift = 54 + divisor.ilog2();
        // One division of 64 bits, which leaves the lowest bits of the reciprocal at 0.
        let reciprocal = (i64::MAX / divisor) << divisor.ilog2();
        Self {
            reciprocal: reciprocal >> 9,
            shift,
        }
    }

    /// The approximate quotient of a value of at most 72 bits, limited to the range of `i32`.
    #[inline(always)]
    fn divide(self, value: i128) -> i32 {
        let quotient = (value * i128::from(self.reciprocal)) >> self.shift;
        quotient.clamp(i32::MIN.into(), i32::MAX.into()) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32, bits: u32, length: usize) -> Vec<i32> {
        let mut state = seed;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as i32 >> (32 - bits)
            })
            .collect()
    }

    #[test]
    fn division_is_accurate() {
        for divisor in [1, 2, 3, 1_000_003, (1 << 31) - 1, 1 << 31] {
            for value in [0, 1, -1, 12_345_678_901, divisor * 40_000, -(1 << 60)] {
                let limited = (value / divisor).clamp(i32::MIN.into(), i32::MAX.into());
                let error = i64::from(Inverse::new(divisor).divide(value.into())) - limited;
                assert!(error.abs() <= 1, "{value} / {divisor}: {error}");
            }
        }
    }

    #[test]
    fn shifted_sums_match_direct_sums() {
        let a = noise(1, 24, 400);
        let b = noise(2, 24, 400);
        let rows = Lagged::new(&a, OWN, 100, 164);
        let columns = Lagged::new(&b, OTHER - 1, 100, 164);
        let mut sums = [[0; OTHER]; OWN + 1];
        accumulate(&mut sums, rows, columns);
        for (row, sums) in sums.iter().enumerate() {
            for (column, &sum) in sums.iter().enumerate() {
                assert_eq!(sum, dot(rows.block(row), columns.block(column)));
            }
        }
    }

    #[test]
    fn learns_a_linear_relation_between_channels() {
        const BITS: u32 = 20;
        // The regularization makes the coefficients slightly too small, so the error grows with
        // the amplitude.
        const TOLERANCE: i64 = 2 + (1 << (BITS - 1 - 16));
        let other = noise(3, BITS, 5_000);
        let mut own = vec![0; 5_000];
        let mut model = LeastSquares::new(true);
        for at in PADDING..own.len() {
            own[at] = (other[at] - other[at - 1]) / 2 + own[at - 1] / 4;
            let predicted = model.predict(&own, Some(&other), at) >> PREDICTION_BITS;
            if at > 1_000 {
                assert!((predicted - i64::from(own[at])).abs() <= TOLERANCE);
            }
            model.update(&own, Some(&other), at);
        }
    }

    #[test]
    fn extreme_input_does_not_overflow() {
        let limit = 1 << 23;
        for period in [1, 2, 3, 700] {
            let own: Vec<_> = (0..5_000)
                .map(|i| {
                    if i / period % 2 == 0 {
                        limit - 1
                    } else {
                        -limit
                    }
                })
                .collect();
            let mut model = LeastSquares::new(false);
            for at in PADDING..own.len() {
                model.predict(&own, Some(&own), at);
                model.update(&own, Some(&own), at);
            }
        }
    }
}
