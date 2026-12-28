//! First stage: linear prediction from recent samples of both channels of a pair.
//!
//! After each block, the coefficients are solved again for the least squared error over the recent
//! past. The decoder has the same past, so the coefficients are not stored.

use crate::lanes::F64s;

/// Samples of the predicted channel that are used.
pub const OWN: usize = 16;
/// Samples of the other channel that are used.
pub const OTHER: usize = 8;
/// Zeros that must precede the first sample of each channel.
pub const PADDING: usize = OWN + 1;

const INPUTS: usize = OWN + OTHER;
/// The coefficients are solved again after this many samples.
pub const BLOCK: usize = 128;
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
        if position.is_multiple_of(BLOCK) || matches!(position, 16 | 32 | 64) {
            self.add_block(own, other, self.block_start, end);
            self.solve(other.is_some());
            self.block_start = end;
        }
    }

    #[inline(always)]
    fn add_block(&mut self, own: &[i32], other: Option<&[i32]>, start: usize, end: usize) {
        let own = Lagged::new(own, OWN, start, end);
        accumulate::<true, _, _>(&mut self.own, own, own);
        if let Some(other) = other {
            let other = Lagged::new(other, OTHER - self.ahead, start, end);
            accumulate::<false, _, _>(&mut self.cross, own, other);
            accumulate::<true, _, _>(&mut self.other, other, other);
        }
    }

    /// Keeps the old coefficients if there is no solution.
    #[inline(always)]
    fn solve(&mut self, stereo: bool) {
        let inputs = if stereo { INPUTS } else { OWN };
        let mut equations = Equations::new(inputs);
        for row in 0..=OWN {
            let to = if row == OWN { TARGET } else { row };
            for column in 0..OWN.min(row + 1) {
                equations.set(to, column, self.own[row][column]);
            }
        }
        if stereo {
            for column in 0..OTHER {
                for row in 0..OWN {
                    equations.set(OWN + column, row, self.cross[row][column]);
                }
                equations.set(TARGET, OWN + column, self.cross[OWN][column]);
                for row in column..OTHER {
                    equations.set(OWN + row, OWN + column, self.other[row][column]);
                }
            }
        }
        if let Some(solution) = equations.solve(self.own[OWN][OWN]) {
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
/// and column need a full sum; the others follow by exchanging one product at each end. If the rows
/// are the columns, only the lower triangle is added up.
#[inline(always)]
fn accumulate<const SYMMETRIC: bool, const ROWS: usize, const COLUMNS: usize>(
    sums: &mut [[i64; COLUMNS]; ROWS],
    rows: Lagged,
    columns: Lagged,
) {
    let mut block = [[0; COLUMNS]; ROWS];
    for row in (0..ROWS).rev() {
        let columns_needed = if SYMMETRIC { row + 1 } else { COLUMNS };
        for column in (0..columns_needed).rev() {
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

/// The row of [`Equations`] with the right sides.
const TARGET: usize = INPUTS;

/// Linear equations with a symmetric matrix, of which only the lower triangle is used.
struct Equations {
    rows: [[F64s; INPUTS / 4]; INPUTS + 1],
    inputs: usize,
}

impl Equations {
    #[inline(always)]
    fn new(inputs: usize) -> Self {
        Self {
            rows: [[F64s::all(0.0); INPUTS / 4]; INPUTS + 1],
            inputs,
        }
    }

    #[inline(always)]
    fn get(&self, row: usize, column: usize) -> f64 {
        self.rows[row][column / 4].0[column % 4]
    }

    #[inline(always)]
    fn set(&mut self, row: usize, column: usize, value: i64) {
        self.rows[row][column / 4].0[column % 4] = value as f64;
    }

    /// Cholesky decomposition, which needs no sums along the rows. Such sums would be slow, or
    /// depend on the size of the vectors.
    ///
    /// `energy` is the sum of squares of the predicted samples.
    #[expect(
        clippy::needless_range_loop,
        reason = "the indices belong to several arrays"
    )]
    #[inline(always)]
    fn solve(mut self, energy: i64) -> Option<[i32; INPUTS]> {
        /// Added to the diagonal, for inputs that are silent or depend on each other. The part
        /// that depends on the energy outweighs the rounding errors of the decomposition.
        const REGULARIZATION: f64 = 512.0;
        const RELATIVE_REGULARIZATION: f64 = 1.0 / (1 << 20) as f64;

        let inputs = self.inputs;
        let diagonal = (0..inputs).map(|i| self.get(i, i));
        let largest = diagonal.fold(energy as f64, f64::max);
        let regularization = REGULARIZATION + largest * RELATIVE_REGULARIZATION;
        for i in 0..inputs {
            self.rows[i][i / 4].0[i % 4] += regularization;
        }

        let mut inverse = [0.0; INPUTS];
        for step in 0..inputs {
            let square = self.get(step, step);
            if square <= 0.0 {
                return None;
            }
            inverse[step] = 1.0 / square.sqrt();
            let mut factors = [F64s::all(0.0); INPUTS / 4];
            for row in (step + 1..inputs).chain([TARGET]) {
                let factor = self.get(row, step) * inverse[step];
                self.rows[row][step / 4].0[step % 4] = factor;
                if row < TARGET {
                    factors[row / 4].0[row % 4] = factor;
                }
            }
            // Whole vectors also change numbers that are not used any more.
            for row in (step + 1..inputs).chain([TARGET]) {
                let factor = F64s::all(self.get(row, step));
                let last = row.min(inputs - 1) / 4;
                for part in (step + 1) / 4..=last {
                    self.rows[row][part] = self.rows[row][part] - factor * factors[part];
                }
            }
        }

        let mut solution = [0; INPUTS];
        for row in (0..inputs).rev() {
            let value = self.get(TARGET, row) * inverse[row];
            solution[row] = (value * f64::from(1 << COEFFICIENT_BITS)) as i32;
            for part in 0..=row / 4 {
                self.rows[TARGET][part] =
                    self.rows[TARGET][part] - F64s::all(value) * self.rows[row][part];
            }
        }
        Some(solution)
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
    fn shifted_sums_match_direct_sums() {
        let a = noise(1, 24, 400);
        let b = noise(2, 24, 400);
        let rows = Lagged::new(&a, OWN, 100, 164);
        let columns = Lagged::new(&b, OTHER - 1, 100, 164);
        let mut sums = [[0; OTHER]; OWN + 1];
        accumulate::<false, _, _>(&mut sums, rows, columns);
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
