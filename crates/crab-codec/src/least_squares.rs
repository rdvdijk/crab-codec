//! First stage: linear prediction from recent samples of both channels of a pair.
//!
//! After each block, the coefficients are solved again for the least squared error over the recent
//! past. The decoder has the same past, so the coefficients are not stored.
//!
//! Several solvers can work side by side. A long memory is best for steady sound and a short one for
//! sudden changes, so each solver counts for more when it did well lately.

use crate::lanes::F64s;
use crate::settings;
use std::ops::Range;

/// The most inputs from the predicted channel, and from the other one.
const MAX_OWN: usize = 32;
const MAX_OTHER: usize = MAX_OWN / 2;
/// Zeros that must precede the first sample of each channel.
pub const PADDING: usize = MAX_OWN + 1;
/// The most samples between two updates of the coefficients.
pub const MAX_BLOCK: usize = 128;
const COEFFICIENT_BITS: u32 = 24;

/// Predictions are in units of 1/256 of a sample step.
pub const PREDICTION_BITS: u32 = 8;

pub struct LeastSquares {
    solvers: Vec<(Solver, Record)>,
    schedules: Vec<Schedule>,
    products: Box<Products>,
    /// The average of all solvers.
    prediction: i64,
    /// 1 if the current sample of the other channel is already known.
    ahead: usize,
    /// Samples before the current window.
    earlier: usize,
}

/// When a solver learns, and how well it predicted lately.
struct Record {
    /// The coefficients are solved again after this many samples.
    block: usize,
    prediction: i64,
    /// Average of the squared errors.
    square: f64,
}

/// Solvers with blocks of the same length, which can share their sums of products.
struct Schedule {
    block: usize,
    block_start: usize,
    /// Sum of the squared errors in the block.
    errors: f64,
    /// The most inputs that any of the solvers takes from the predicted channel.
    own: usize,
}

impl LeastSquares {
    pub fn new(solvers: &[settings::Solver], other_is_ahead: bool) -> Self {
        let mut schedules: Vec<Schedule> = Vec::new();
        for solver in solvers {
            let (block, own) = (usize::from(solver.block), usize::from(solver.samples));
            match schedules.iter_mut().find(|other| other.block == block) {
                Some(schedule) => schedule.own = schedule.own.max(own),
                None => schedules.push(Schedule {
                    block,
                    block_start: PADDING,
                    errors: 0.0,
                    own,
                }),
            }
        }
        let record = |solver: &settings::Solver| Record {
            block: solver.block.into(),
            prediction: 0,
            square: 65_536.0,
        };
        let solvers = solvers.iter();
        Self {
            solvers: solvers
                .map(|&solver| (Solver::new(solver), record(&solver)))
                .collect(),
            schedules,
            products: Box::new(Products::new()),
            prediction: 0,
            ahead: usize::from(other_is_ahead),
            earlier: 0,
        }
    }

    /// Must be called after each window. For the next one, the slices start with the last [`PADDING`]
    /// samples of this one, which must have held whole blocks of [`MAX_BLOCK`].
    pub fn move_window(&mut self) {
        self.earlier += self.schedules[0].block_start - PADDING;
        for schedule in &mut self.schedules {
            schedule.block_start = PADDING;
        }
    }

    /// Predicts `own[at]` from the samples before it. The result is in `-limit..=limit`.
    #[inline(always)]
    pub fn predict(&mut self, own: &[i32], other: Option<&[i32]>, at: usize, limit: i64) -> i64 {
        // The inputs end here.
        let other = other.map(|other| &other[..at + self.ahead]);
        let own = &own[..at];
        for (solver, record) in &mut self.solvers {
            let prediction = match solver {
                Solver::Small(system) => system.predict(own, other),
                Solver::Medium(system) => system.predict(own, other),
                Solver::Large(system) => system.predict(own, other),
            };
            record.prediction = prediction.clamp(-limit, limit);
        }
        self.prediction = if let [(_, only)] = &self.solvers[..] {
            only.prediction
        } else {
            let (mut sum, mut weights) = (0.0, 0.0);
            for (_, record) in &self.solvers {
                let weight = 1.0 / (record.square * record.square);
                sum += weight * record.prediction as f64;
                weights += weight;
            }
            ((sum / weights) as i64).clamp(-limit, limit)
        };
        self.prediction
    }

    /// Must be called after each sample, once `own[at]` is known.
    #[inline(always)]
    pub fn update(&mut self, own: &[i32], other: Option<&[i32]>, at: usize) {
        /// Keeps the weights finite when a prediction is perfect.
        const LEAST: f64 = 4_096.0;
        const RATE: f64 = 1.0 / 64.0;
        /// The square of one sample step, so that silence does not count for much more than quiet
        /// sound.
        const LEAST_ERROR: f64 = 65_536.0;
        let sample = i64::from(own[at]) << PREDICTION_BITS;
        let error = (sample - self.prediction) as f64;
        for schedule in &mut self.schedules {
            schedule.errors += error * error;
        }
        if self.solvers.len() > 1 {
            for (_, record) in &mut self.solvers {
                let error = (sample - record.prediction) as f64;
                record.square += (error * error + LEAST - record.square) * RATE;
            }
        }

        let end = at + 1;
        let position = self.earlier + end - PADDING;
        // All blocks have a multiple of 16 samples.
        if !position.is_multiple_of(16) {
            return;
        }
        for schedule in &mut self.schedules {
            // Short blocks at first, so that prediction starts early in the frame.
            if !position.is_multiple_of(schedule.block) && !matches!(position, 16 | 32 | 64) {
                continue;
            }
            let time = schedule.block_start..end;
            schedule.block_start = end;
            // The least squares would otherwise mostly follow the few blocks with large errors.
            let average = schedule.errors / time.len() as f64;
            let weight = 1.0 / (average + LEAST_ERROR).sqrt();
            schedule.errors = 0.0;
            self.products
                .add_up(own, other, time, self.ahead, schedule.own);
            let stereo = other.is_some();
            for (solver, record) in &mut self.solvers {
                if record.block == schedule.block {
                    solver.learn(&self.products, stereo, weight);
                }
            }
        }
    }
}

/// Fixed sizes make the loops much faster.
enum Solver {
    Small(Box<System<8, 4, 9, 3, 13>>),
    Medium(Box<System<16, 8, 17, 6, 25>>),
    Large(Box<System<32, 16, 33, 12, 49>>),
}

impl Solver {
    fn new(settings: settings::Solver) -> Self {
        match settings.samples {
            8 => Self::Small(Box::new(System::new(settings))),
            16 => Self::Medium(Box::new(System::new(settings))),
            32 => Self::Large(Box::new(System::new(settings))),
            _ => unreachable!("the settings were checked"),
        }
    }

    #[inline(always)]
    fn learn(&mut self, products: &Products, stereo: bool, weight: f64) {
        match self {
            Self::Small(system) => system.learn(products, stereo, weight),
            Self::Medium(system) => system.learn(products, stereo, weight),
            Self::Large(system) => system.learn(products, stereo, weight),
        }
    }
}

/// Predicts from `OWN` samples of the predicted channel and `OTHER` samples of the other one.
///
/// The other sizes follow from these: `ROWS` is `OWN + 1`, and [`Equations`] describes the last two.
struct System<
    const OWN: usize,
    const OTHER: usize,
    const ROWS: usize,
    const PARTS: usize,
    const EQUATIONS: usize,
> {
    /// Covariances of the inputs, with the sample to predict as the last row and column.
    own: [[f64; ROWS]; ROWS],
    cross: [[f64; OTHER]; ROWS],
    other: [[f64; OTHER]; OTHER],
    /// The weights of all blocks together.
    weights: f64,
    for_own: [i32; OWN],
    for_other: [i32; OTHER],
    /// Older blocks lose this part of their weight with every new block.
    forgotten: f64,
}

impl<
    const OWN: usize,
    const OTHER: usize,
    const ROWS: usize,
    const PARTS: usize,
    const EQUATIONS: usize,
> System<OWN, OTHER, ROWS, PARTS, EQUATIONS>
{
    const TARGET: usize = OWN + OTHER;

    fn new(settings: settings::Solver) -> Self {
        const {
            assert!(ROWS == OWN + 1 && PARTS * 4 == OWN + OTHER && EQUATIONS == OWN + OTHER + 1);
            assert!(OWN <= MAX_OWN && OTHER <= MAX_OTHER);
        }
        Self {
            own: [[0.0; ROWS]; ROWS],
            cross: [[0.0; OTHER]; ROWS],
            other: [[0.0; OTHER]; OTHER],
            weights: 0.0,
            for_own: [0; OWN],
            for_other: [0; OTHER],
            forgotten: 1.0 / f64::from(1_u32 << settings.memory),
        }
    }

    /// Predicts from the last elements of the slices.
    #[inline(always)]
    fn predict(&self, own: &[i32], other: Option<&[i32]>) -> i64 {
        let mut sum = dot(&self.for_own, &own[own.len() - OWN..]);
        if let Some(other) = other {
            sum += dot(&self.for_other, &other[other.len() - OTHER..]);
        }
        sum >> (COEFFICIENT_BITS - PREDICTION_BITS)
    }

    #[inline(always)]
    fn learn(&mut self, products: &Products, stereo: bool, weight: f64) {
        let kept = 1.0 - self.forgotten;
        self.weights = self.weights * kept + weight;
        age(&mut self.own, &products.own, kept, weight);
        if stereo {
            age(&mut self.cross, &products.cross, kept, weight);
            age(&mut self.other, &products.other, kept, weight);
        }
        self.solve(stereo);
    }

    /// Keeps the old coefficients if there is no solution.
    #[inline(always)]
    fn solve(&mut self, stereo: bool) {
        let inputs = if stereo { OWN + OTHER } else { OWN };
        let mut equations = Equations::<PARTS, EQUATIONS>::new(inputs);
        for (row, sums) in self.own.iter().enumerate() {
            let to = if row == OWN { Self::TARGET } else { row };
            for (column, &sum) in sums[..OWN.min(row + 1)].iter().enumerate() {
                equations.set(to, column, sum);
            }
        }
        if stereo {
            for (row, sums) in self.cross.iter().enumerate() {
                for (column, &sum) in sums.iter().enumerate() {
                    if row == OWN {
                        equations.set(Self::TARGET, OWN + column, sum);
                    } else {
                        equations.set(OWN + column, row, sum);
                    }
                }
            }
            for (row, sums) in self.other.iter().enumerate() {
                for (column, &sum) in sums[..=row].iter().enumerate() {
                    equations.set(OWN + row, OWN + column, sum);
                }
            }
        }
        if let Some(solution) = equations.solve(self.own[OWN][OWN], self.weights * self.forgotten) {
            let coefficient = |i: usize| solution[i / 4][i % 4];
            self.for_own = std::array::from_fn(coefficient);
            self.for_other = std::array::from_fn(|i| coefficient(OWN + i));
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

/// Sums of products over one block, for the most inputs that a solver can have.
///
/// If there are fewer inputs, only the last rows and columns are used. The last ones are always the
/// newest.
struct Products {
    own: [[i64; MAX_OWN + 1]; MAX_OWN + 1],
    cross: [[i64; MAX_OTHER]; MAX_OWN + 1],
    other: [[i64; MAX_OTHER]; MAX_OTHER],
}

impl Products {
    const fn new() -> Self {
        Self {
            own: [[0; MAX_OWN + 1]; MAX_OWN + 1],
            cross: [[0; MAX_OTHER]; MAX_OWN + 1],
            other: [[0; MAX_OTHER]; MAX_OTHER],
        }
    }

    #[inline(always)]
    fn add_up(
        &mut self,
        own: &[i32],
        other: Option<&[i32]>,
        time: Range<usize>,
        ahead: usize,
        inputs: usize,
    ) {
        let own = Lagged::new(own, MAX_OWN, time.start, time.end);
        let first = (MAX_OWN - inputs, MAX_OTHER - inputs / 2);
        multiply::<true, _, _>(&mut self.own, own, own, (first.0, first.0));
        if let Some(other) = other {
            let other = Lagged::new(other, MAX_OTHER - ahead, time.start, time.end);
            multiply::<false, _, _>(&mut self.cross, own, other, first);
            multiply::<true, _, _>(&mut self.other, other, other, (first.1, first.1));
        }
    }
}

/// Adds up the products of all pairs of inputs over the block, from the `first` row and column on.
///
/// Inputs `(i, j)` see the same products as `(i + 1, j + 1)`, one sample later. Only the last row
/// and column need a full sum; the others follow by exchanging one product at each end. If the rows
/// are the columns, only the lower triangle is added up.
#[inline(always)]
fn multiply<const SYMMETRIC: bool, const ROWS: usize, const COLUMNS: usize>(
    sums: &mut [[i64; COLUMNS]; ROWS],
    rows: Lagged,
    columns: Lagged,
    first: (usize, usize),
) {
    for row in (first.0..ROWS).rev() {
        let end = if SYMMETRIC { row + 1 } else { COLUMNS };
        for column in (first.1..end).rev() {
            sums[row][column] = if row == ROWS - 1 || column == COLUMNS - 1 {
                dot(rows.block(row), columns.block(column))
            } else {
                let product = |time| rows.at(time, row + 1) * columns.at(time, column + 1);
                sums[row + 1][column + 1] + product(rows.start - 1) - product(rows.end - 1)
            };
        }
    }
}

/// Reduces the weight of older blocks and adds the last rows and columns of a new one.
///
/// Sums that fade away in silence become 0, before they are so small that some programs make the
/// processor round them to 0.
#[inline(always)]
fn age<const R: usize, const C: usize, const ROWS: usize, const COLUMNS: usize>(
    sums: &mut [[f64; C]; R],
    block: &[[i64; COLUMNS]; ROWS],
    kept: f64,
    weight: f64,
) {
    const LEAST: f64 = 1.0 / (1_u64 << 63) as f64;
    for (sums, block) in sums.iter_mut().zip(&block[ROWS - R..]) {
        for (sum, block) in sums.iter_mut().zip(&block[COLUMNS - C..]) {
            let new = *sum * kept + *block as f64 * weight;
            *sum = if new.abs() < LEAST { 0.0 } else { new };
        }
    }
}

/// Linear equations with a symmetric matrix, of which only the lower triangle is used.
///
/// There is room for `4 * PARTS` inputs. The row after them, the last of the `ROWS`, has the right
/// sides.
struct Equations<const PARTS: usize, const ROWS: usize> {
    rows: [[F64s; PARTS]; ROWS],
    inputs: usize,
}

impl<const PARTS: usize, const ROWS: usize> Equations<PARTS, ROWS> {
    const TARGET: usize = ROWS - 1;

    #[inline(always)]
    fn new(inputs: usize) -> Self {
        Self {
            rows: [[F64s::all(0.0); PARTS]; ROWS],
            inputs,
        }
    }

    #[inline(always)]
    fn get(&self, row: usize, column: usize) -> f64 {
        self.rows[row][column / 4].0[column % 4]
    }

    #[inline(always)]
    fn set(&mut self, row: usize, column: usize, value: f64) {
        self.rows[row][column / 4].0[column % 4] = value;
    }

    /// Cholesky decomposition, which needs no sums along the rows. Such sums would be slow, or
    /// depend on the size of the vectors.
    ///
    /// `energy` is the sum of squares of the predicted samples, and `weight` the average weight of
    /// a block.
    #[inline(always)]
    fn solve(mut self, energy: f64, weight: f64) -> Option<[[i32; 4]; PARTS]> {
        /// Added to the diagonal, for inputs that are silent or depend on each other. The part
        /// that depends on the energy outweighs the rounding errors of the decomposition.
        const REGULARIZATION: f64 = 512.0;
        const RELATIVE_REGULARIZATION: f64 = 1.0 / (1 << 20) as f64;

        let inputs = self.inputs;
        let diagonal = (0..inputs).map(|i| self.get(i, i));
        let largest = diagonal.fold(energy, f64::max);
        let regularization = REGULARIZATION * weight + largest * RELATIVE_REGULARIZATION;
        for i in 0..inputs {
            self.rows[i][i / 4].0[i % 4] += regularization;
        }

        let mut inverse = [0.0; ROWS];
        for step in 0..inputs {
            let square = self.get(step, step);
            if square <= 0.0 {
                return None;
            }
            inverse[step] = 1.0 / square.sqrt();
            let mut factors = [F64s::all(0.0); PARTS];
            for row in (step + 1..inputs).chain([Self::TARGET]) {
                let factor = self.get(row, step) * inverse[step];
                self.rows[row][step / 4].0[step % 4] = factor;
                if row < Self::TARGET {
                    factors[row / 4].0[row % 4] = factor;
                }
            }
            // Whole vectors also change numbers that are not used any more.
            for row in (step + 1..inputs).chain([Self::TARGET]) {
                let factor = F64s::all(self.get(row, step));
                let last = row.min(inputs - 1) / 4;
                for part in (step + 1) / 4..=last {
                    self.rows[row][part] = self.rows[row][part] - factor * factors[part];
                }
            }
        }

        let mut solution = [[0; 4]; PARTS];
        for row in (0..inputs).rev() {
            let value = self.get(Self::TARGET, row) * inverse[row];
            solution[row / 4][row % 4] = (value * f64::from(1 << COEFFICIENT_BITS)) as i32;
            for part in 0..=row / 4 {
                self.rows[Self::TARGET][part] =
                    self.rows[Self::TARGET][part] - F64s::all(value) * self.rows[row][part];
            }
        }
        Some(solution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crab_test_signals::Noise;

    fn noise(seed: u32, bits: u32, length: usize) -> Vec<i32> {
        let mut noise = Noise::new(seed);
        (0..length).map(|_| noise.sample(bits)).collect()
    }

    #[test]
    fn shifted_sums_match_direct_sums() {
        let a = noise(1, 24, 400);
        let b = noise(2, 24, 400);
        let rows = Lagged::new(&a, 16, 100, 164);
        let columns = Lagged::new(&b, 7, 100, 164);
        let mut sums = [[0; 8]; 17];
        multiply::<false, _, _>(&mut sums, rows, columns, (0, 0));
        for (row, sums) in sums.iter().enumerate() {
            for (column, &sum) in sums.iter().enumerate() {
                assert_eq!(sum, dot(rows.block(row), columns.block(column)));
            }
        }
    }

    const SIZES: [u8; 3] = [8, 16, 32];

    fn solver(samples: u8) -> settings::Solver {
        settings::Solver {
            samples,
            block: 128,
            memory: 3,
        }
    }

    #[test]
    fn solvers_do_not_mix_up_their_sums() {
        let own = noise(4, 16, 3_000);
        let other = noise(5, 16, 3_000);
        let all = SIZES.map(solver);
        let run = |solvers: &[settings::Solver]| {
            let mut model = LeastSquares::new(solvers, true);
            for at in PADDING..own.len() {
                model.predict(&own, Some(&other), at, 1 << 24);
                // Their average sets the weight of each block, which has to be the same for all.
                model.prediction = 0;
                model.update(&own, Some(&other), at);
            }
            let records = model.solvers.into_iter();
            let records: Vec<_> = records.map(|(_, r)| (r.prediction, r.square)).collect();
            records
        };
        let predictions: Vec<_> = run(&all).into_iter().map(|record| record.0).collect();
        let alone = all.map(|solver| run(&[solver])[0].0);
        assert_eq!(predictions, alone);
    }

    #[test]
    fn learns_a_linear_relation_between_channels() {
        const BITS: u32 = 20;
        // The regularization makes the coefficients slightly too small, so the error grows with
        // the amplitude. The largest one was 20 for 60 different seeds.
        const TOLERANCE: i64 = 4 + (1 << (BITS - 1 - 15));
        let other = noise(3, BITS, 5_000);
        let mut models: Vec<_> = SIZES.iter().map(|&size| vec![solver(size)]).collect();
        models.push(SIZES.map(solver).to_vec());
        for solvers in models {
            let mut own = vec![0; 5_000];
            let mut model = LeastSquares::new(&solvers, true);
            for at in PADDING..own.len() {
                own[at] = (other[at] - other[at - 1]) / 2 + own[at - 1] / 4;
                let predicted = model.predict(&own, Some(&other), at, i64::MAX) >> PREDICTION_BITS;
                if at > 1_000 {
                    assert!((predicted - i64::from(own[at])).abs() <= TOLERANCE);
                }
                model.update(&own, Some(&other), at);
            }
        }
    }

    #[test]
    fn extreme_input_does_not_overflow() {
        let limit = 1_i64 << 23;
        for period in [1, 2, 3, 700] {
            let own: Vec<_> = (0..5_000)
                .map(|i| {
                    if i / period % 2 == 0 {
                        limit as i32 - 1
                    } else {
                        -limit as i32
                    }
                })
                .collect();
            let solvers = SIZES.map(|samples| settings::Solver {
                memory: 7,
                ..solver(samples)
            });
            let mut model = LeastSquares::new(&solvers, false);
            for at in PADDING..own.len() {
                model.predict(&own, Some(&own), at, limit << PREDICTION_BITS);
                model.update(&own, Some(&own), at);
            }
        }
    }
}
