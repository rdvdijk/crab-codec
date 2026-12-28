//! Finds good coefficients for a part of the audio.
//!
//! Everything is calculated from sums of products of the samples, without trying anything out:
//!
//! - The sums of a block are those of its halves added up. This makes it cheap to compare ways to
//!   divide the part.
//! - Solving for all coefficients also shows how large the error is with only the first ones.
//! - Rounding a coefficient adds an error that follows from the rounding step.
//!
//! The results do not have to be exact, but they have to be the same on all processors, so that
//! the same audio always gives the same file.

use crate::lanes::{F64s, Lanes};
use crate::simd::{self, Kernels, Task};
use crate::stored::{
    Block, OTHER, OWN, PADDING, PART, Prediction, SMALLEST_BLOCK, input, max_coefficients,
    usual_size,
};

/// How far back the sums of products look, including the current sample.
const BACK: usize = OWN + 1;
/// Coefficients are only used in groups of this size.
const GROUP: usize = 4;
const MAX_SHIFT: u32 = 14;
const _: () = assert!(MAX_SHIFT <= crate::stored::MAX_SHIFT && PADDING >= OWN);

/// `windows` has one or two channels. Each has [`PADDING`] samples from before the part.
pub fn find_blocks(windows: &[Vec<i32>]) -> Vec<Block> {
    divide(windows, 0, PART, windows[0].len() - PADDING).blocks
}

struct Division {
    blocks: Vec<Block>,
    /// Estimated size in bits.
    size: f64,
    sums: Sums,
}

fn divide(windows: &[Vec<i32>], start: usize, size: usize, end: usize) -> Division {
    let half = size / 2;
    if size == SMALLEST_BLOCK {
        let end = end.min(start + size);
        // Only for this block, because these numbers take twice as much memory as the samples.
        let to_float = |window: &Vec<i32>| {
            let samples = &window[start..PADDING + end];
            samples.iter().map(|&sample| f64::from(sample)).collect()
        };
        let channels: Vec<Vec<f64>> = windows.iter().map(to_float).collect();
        let sums = simd::run(AddUp(&channels));
        let (block, size) = fit(&sums, windows.len(), end - start);
        return Division {
            blocks: vec![block],
            size,
            sums,
        };
    }
    let mut parts = divide(windows, start, half, end);
    if start + half >= end {
        return parts;
    }
    let second = divide(windows, start + half, half, end);
    for (sum, other) in parts.sums.0.iter_mut().zip(&second.sums.0) {
        *sum += other;
    }
    parts.size += second.size;
    let (whole, size) = fit(&parts.sums, windows.len(), size.min(end - start));
    if size <= parts.size {
        parts.blocks = vec![whole];
        parts.size = size;
    } else {
        parts.blocks.extend(second.blocks);
    }
    parts
}

/// The sum of `a[t - i] * b[t - j]` over all `t` in a block, for all channels `a` and `b` and all
/// `i` and `j` below [`BACK`]. Rows are ordered by `a`, then by `i`, and columns likewise.
struct Sums(Vec<f64>);

/// Each channel has [`PADDING`] samples from before the block.
struct AddUp<'a>(&'a [Vec<f64>]);

impl Task for AddUp<'_> {
    type Output = Sums;

    #[inline(always)]
    fn run<K: Kernels>(self, _: K) -> Sums {
        let Self(channels) = self;
        let side = channels.len() * BACK;
        let mut sums = vec![0.0; side * side];
        for (a, now) in channels.iter().enumerate() {
            for (b, past) in channels.iter().enumerate() {
                let products = products(&now[PADDING..], &past[PADDING - OWN..]);
                for (back, product) in products.into_iter().rev().enumerate() {
                    sums[a * BACK * side + b * BACK + back] = product;
                    sums[(b * BACK + back) * side + a * BACK] = product;
                }
            }
        }

        // Looking one sample further back changes only the products at both ends of the block.
        let past = |end: usize| -> Vec<[f64; OWN]> {
            let past = |channel: &Vec<f64>| {
                let mut past = *channel[..PADDING + end].last_chunk().expect("has padding");
                past.reverse();
                past
            };
            channels.iter().map(past).collect()
        };
        let (added, removed) = (past(0), past(channels[0].len() - PADDING));
        for a in 0..channels.len() {
            for i in 0..OWN {
                let row = a * BACK + i;
                let (old, new) = sums[row * side..][..2 * side].split_at_mut(side);
                let (add, remove) = (added[a][i], removed[a][i]);
                for b in 0..channels.len() {
                    let old = &old[b * BACK..][..OWN];
                    let new = &mut new[b * BACK + 1..][..OWN];
                    for j in 0..OWN {
                        new[j] = old[j] + add * added[b][j] - remove * removed[b][j];
                    }
                }
            }
        }
        Sums(sums)
    }
}

/// The sum of `now[t] * past[t + i]` over all `t`, for each `i` up to and including [`OWN`].
#[inline(always)]
fn products(now: &[f64], past: &[f64]) -> [f64; BACK] {
    let mut sums = [F64s::all(0.0); OWN / 4];
    let mut last = 0.0;
    for (&now, past) in now.iter().zip(past.windows(BACK)) {
        let (parts, _) = past.as_chunks::<4>();
        for i in 0..OWN / 4 {
            sums[i] = sums[i] + F64s::all(now) * Lanes(parts[i]);
        }
        last += now * past[OWN];
    }
    std::array::from_fn(|i| if i < OWN { sums[i / 4].0[i % 4] } else { last })
}

/// The best predictions for a block, and an estimate of its size in bits.
fn fit(sums: &Sums, channels: usize, samples: usize) -> (Block, f64) {
    let mut total = 0.0;
    let predictions = (0..channels).map(|channel| {
        let (prediction, size) = simd::run(Solve {
            sums,
            channels,
            channel,
            samples: samples as f64,
        });
        total += size;
        prediction
    });
    let block = Block {
        predictions: predictions.collect(),
        length: samples,
    };
    (block, total)
}

struct Solve<'a> {
    sums: &'a Sums,
    channels: usize,
    channel: usize,
    samples: f64,
}

const INPUTS: usize = OWN + OTHER;
/// One column more than there are inputs, rounded up to whole vectors.
const COLUMNS: usize = INPUTS / 4 + 1;
type Row = [F64s; COLUMNS];

/// Removes from row `i` what the finished row already explains.
#[inline(always)]
fn subtract(row: &mut Row, finished: &Row, i: usize) {
    let factor = F64s::all(finished[i / 4].0[i % 4]);
    for part in i / 4..COLUMNS {
        row[part] = row[part] - factor * finished[part];
    }
}

impl Task for Solve<'_> {
    type Output = (Prediction, f64);

    #[inline(always)]
    fn run<K: Kernels>(self, _: K) -> (Prediction, f64) {
        let Self {
            sums: Sums(sums),
            channels,
            channel,
            samples,
        } = self;
        let has_other = channels == 2;
        let count = max_coefficients(has_other);
        let side = channels * BACK;
        let target = channel * BACK;
        let column = |i| match input(i, has_other) {
            (false, back) => target + back + 1,
            // The second channel can use the current sample of the first one.
            (true, back) => (1 - channel) * BACK + back + 1 - channel,
        };
        let energy = sums[target * side + target];

        // The upper half of the matrix, with the products with the predicted samples at the end.
        let mut matrix: [Row; INPUTS] = [[F64s::all(0.0); COLUMNS]; INPUTS];
        let columns: [usize; INPUTS] =
            std::array::from_fn(|i| if i < count { column(i) } else { 0 });
        // Keeps the solution stable, also if the sums are not exact.
        let extra = samples * 0.1 + energy * 1e-9;
        for (i, row) in matrix[..count].iter_mut().enumerate() {
            let sums = &sums[columns[i] * side..][..side];
            for (j, &column) in columns[..count].iter().enumerate().skip(i) {
                row[j / 4].0[j % 4] = sums[column];
            }
            row[i / 4].0[i % 4] += extra;
            row[INPUTS / 4].0[0] = sums[target];
        }

        let size = |error: f64| samples * 0.5 * log2(error.max(0.0) / samples + 0.3);
        let mut best = (size(energy), 0, 0);
        let mut error = energy;
        // Of all inputs so far together.
        let mut input_energy = 0.0;
        let mut coefficient_bits = 0.0;
        for k in 0..count {
            // Rows are finished in groups. The rows after the group are updated only once, which
            // takes less time than doing it for each row.
            let group = k - k % GROUP;
            let (done, rest) = matrix.split_at_mut(k);
            let row = &mut rest[0];
            for finished in &done[group..] {
                subtract(row, finished, k);
            }
            let diagonal = row[k / 4].0[k % 4];
            if diagonal <= 0.0 {
                break;
            }
            let scale = F64s::all(1.0 / diagonal.sqrt());
            for part in &mut row[k / 4..] {
                *part = *part * scale;
            }
            if (k + 1) % GROUP == 0 {
                let (done, rest) = matrix.split_at_mut(k + 1);
                let [a, b, c, d]: &[Row; GROUP] = done.last_chunk().expect("a whole group");
                for (i, row) in (k + 1..count).zip(rest) {
                    let factor = |finished: &Row| F64s::all(finished[i / 4].0[i % 4]);
                    let factors = (factor(a), factor(b), factor(c), factor(d));
                    for part in i / 4..COLUMNS {
                        let value = row[part] - factors.0 * a[part] - factors.1 * b[part];
                        row[part] = value - factors.2 * c[part] - factors.3 * d[part];
                    }
                }
            }
            let row = &matrix[k];
            let explained = row[INPUTS / 4].0[0];
            error -= explained * explained;
            input_energy += sums[columns[k] * side + columns[k]];
            // Measured: a coefficient of the usual size takes about 3 bits more than the shift.
            coefficient_bits += log2(usual_size(input(k, has_other)) as f64 / 256.0) + 3.0;
            if (k + 1) % GROUP == 0 {
                for shift in 4..=MAX_SHIFT {
                    let used = (k + 1) as f64;
                    let step = 1.0 / f64::from(1 << shift);
                    let rounding = step * step / 12.0 * input_energy;
                    let bits = (used * f64::from(shift) + coefficient_bits).max(used);
                    let size = size(error + rounding) + bits;
                    if size < best.0 {
                        best = (size, k + 1, shift);
                    }
                }
            }
        }

        let (size, used, shift) = best;
        let mut solution = [0.0; INPUTS];
        for i in (0..used).rev() {
            let row = |j: usize| matrix[i][j / 4].0[j % 4];
            let mut value = row(INPUTS);
            for (j, known) in solution[..used].iter().enumerate().skip(i + 1) {
                value -= row(j) * known;
            }
            solution[i] = value / row(i);
        }
        let units = f64::from(1 << shift);
        let round = |value: &f64| (value * units).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
        let prediction = Prediction {
            shift,
            coefficients: solution[..used].iter().map(round).collect(),
        };
        (prediction, size)
    }
}

/// Accurate to about 6 digits. The one of the standard library depends on the system.
#[inline(always)]
fn log2(x: f64) -> f64 {
    const FRACTION_BITS: u32 = 52;
    let bits = x.to_bits();
    let exponent = (bits >> FRACTION_BITS) as i32 - 1023;
    let fraction = f64::from_bits(bits & ((1 << FRACTION_BITS) - 1) | 1023 << FRACTION_BITS);
    let root = std::f64::consts::SQRT_2;
    let t = (fraction - root) / (fraction + root);
    let square = t * t;
    let series = t * (1.0 + square * (1.0 / 3.0 + square * (1.0 / 5.0 + square * (1.0 / 7.0))));
    f64::from(exponent) + 0.5 + series * (2.0 * std::f64::consts::LOG2_E)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log2_is_accurate() {
        for i in 1..10_000 {
            let x = f64::from(i) * f64::from(i) * 0.013;
            assert!((log2(x) - x.log2()).abs() < 1e-6);
        }
    }

    /// Sums that are derived from others are the same as adding up all products.
    #[test]
    fn sums_are_right() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(state as i32 >> 16)
        };
        let channels: Vec<Vec<f64>> = (0..2)
            .map(|_| (0..PADDING + 300).map(|_| noise()).collect())
            .collect();
        let Sums(sums) = simd::run(AddUp(&channels));
        let side = 2 * BACK;
        for row in 0..side {
            for column in 0..side {
                let sample = |i: usize, t: usize| channels[i / BACK][PADDING + t - i % BACK];
                let expected: f64 = (0..300).map(|t| sample(row, t) * sample(column, t)).sum();
                assert_eq!(sums[row * side + column], expected);
            }
        }
    }

    #[test]
    fn finds_how_the_audio_was_made() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as i32 >> 26
        };
        let mut first = vec![0; PADDING];
        let mut second = vec![0; PADDING];
        for t in PADDING..PADDING + 5_000 {
            first.push((first[t - 1] * 3 - first[t - 2] * 2) / 2 / 2 + noise());
            second.push(first[t] / 2 + noise());
        }
        let blocks = find_blocks(&[first, second]);
        assert_eq!(
            blocks.iter().map(|block| block.length).sum::<usize>(),
            5_000
        );
        let [a, b] = &blocks[0].predictions[..] else {
            panic!("one prediction for each channel");
        };
        let value = |prediction: &Prediction, i: usize| {
            f64::from(prediction.coefficients[i]) / f64::from(1 << prediction.shift)
        };
        assert!((value(a, 0) - 0.75).abs() < 0.1 && (value(a, 2) + 0.5).abs() < 0.1);
        assert!((value(b, 1) - 0.5).abs() < 0.1);
    }
}
