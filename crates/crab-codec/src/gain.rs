//! Finding the factor by which audio was amplified.
//!
//! The sample values of such audio lie on a grid. Its spacing is the factor, and shows as a peak in
//! the spectrum of the histogram of the values.

/// With fewer samples, a larger histogram is better, up to [`LARGEST`].
const ENOUGH: usize = 600;
/// Fewer samples say too little about the grid.
const LEAST: usize = 100;
const SMALLEST: usize = 1 << 9;
const LARGEST: usize = 1 << 16;
/// Peaks at lower positions are the shape of the histogram itself.
const FIRST: usize = 8;
/// Samples that are enough to measure a factor well enough for a larger range.
const MEASURED: usize = 1 << 12;

pub struct Peak {
    /// The number of grid lines for each unit, or 1 minus that number.
    frequency: f64,
    /// Samples below this were used to find it.
    range: usize,
}

/// Looks for a grid. Ordinary audio has none.
pub fn find_peak(samples: impl Iterator<Item = i32> + Clone) -> Option<Peak> {
    // Negative ones may have been rounded the other way.
    let samples = samples.filter(|&sample| sample > 0);
    let range = histogram_size(samples.clone())?;
    let frequency = peak_frequency(samples, range)?;
    Some(Peak { frequency, range })
}

/// Where the positive samples are on average: at `start` plus any multiple of `step`.
#[derive(Clone, Copy)]
pub struct Grid {
    pub step: f64,
    pub start: f64,
}

/// Measures the grid with about this step that starts at `start`.
pub fn fixed_grid(samples: &[i32], peak: &Peak, step: f64, start: f64) -> Grid {
    widen(samples, peak.range, Grid { step, start }, Grid::fit_step)
}

/// Measures the grid with about this step, wherever it starts.
pub fn free_grid(samples: &[i32], peak: &Peak, step: f64) -> Grid {
    const STARTS: u32 = 16;
    let near: Vec<_> = up_to(samples, peak.range).take(MEASURED).collect();
    let distance = |grid: &Grid| near.iter().map(|&s| grid.distance(s)).sum::<f64>();
    let start = |i| step * f64::from(i) / f64::from(STARTS);
    let grid = (0..STARTS)
        .map(|i| Grid {
            step,
            start: start(i),
        })
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .expect("there are several");
    widen(samples, peak.range, grid, Grid::fit)
}

fn up_to(samples: &[i32], range: usize) -> impl Iterator<Item = i32> + Clone {
    let samples = samples.iter().copied();
    samples.filter(move |&sample| sample > 0 && sample as usize <= range)
}

/// Measures a grid with louder and louder samples. These give a more exact result, but need a good
/// one to start with.
fn widen(samples: &[i32], mut range: usize, mut grid: Grid, fit: fn(Grid, &[i32]) -> Grid) -> Grid {
    let largest = samples.iter().copied().max().unwrap_or(0) as usize;
    loop {
        let near: Vec<_> = up_to(samples, range).take(MEASURED).collect();
        grid = fit(grid, &near);
        if range >= largest {
            return grid;
        }
        range *= 4;
    }
}

impl Peak {
    /// The spacing of the two grids that give this peak: one of more than 2, and one of less.
    pub fn steps(&self) -> [f64; 2] {
        [1.0 / self.frequency, 1.0 / (1.0 - self.frequency)]
    }
}

impl Grid {
    fn number(self, sample: f64) -> f64 {
        let number = (sample - self.start) / self.step;
        (number + if number < 0.0 { -0.5 } else { 0.5 }) as i32 as f64
    }

    /// Squared, and only useful for comparing.
    fn distance(self, sample: i32) -> f64 {
        let sample = f64::from(sample);
        let error = sample - self.start - self.step * self.number(sample);
        error * error
    }

    /// The step that fits the positive samples best, if this one is almost right.
    pub fn fit_step(self, samples: &[i32]) -> Self {
        let (mut products, mut squares) = (0.0, 0.0);
        for &sample in samples.iter().filter(|&&sample| sample > 0) {
            let number = self.number(sample.into());
            products += (f64::from(sample) - self.start) * number;
            squares += number * number;
        }
        let step = products / squares;
        Self { step, ..self }
    }

    /// The step and start that fit the positive samples best, if these are almost right.
    pub fn fit(self, samples: &[i32]) -> Self {
        let (mut count, mut sum, mut numbers) = (0.0, 0.0, 0.0);
        let (mut products, mut squares) = (0.0, 0.0);
        for &sample in samples.iter().filter(|&&sample| sample > 0) {
            let number = self.number(sample.into());
            let sample = f64::from(sample);
            count += 1.0;
            sum += sample;
            numbers += number;
            products += sample * number;
            squares += number * number;
        }
        let step = (count * products - sum * numbers) / (count * squares - numbers * numbers);
        let start = (sum - step * numbers) / count;
        Self { step, start }
    }
}

/// The smallest power of two with enough samples below it.
fn histogram_size(samples: impl Iterator<Item = i32>) -> Option<usize> {
    let mut counts = [0; 32];
    for sample in samples {
        counts[sample.ilog2() as usize] += 1;
    }
    let mut below = 0;
    for (log2, count) in counts.into_iter().enumerate() {
        below += count;
        let size = 2 << log2;
        if size > LARGEST {
            break;
        }
        if size >= SMALLEST && (below >= ENOUGH || below >= LEAST && size == LARGEST) {
            return Some(size);
        }
    }
    None
}

fn peak_frequency(samples: impl Iterator<Item = i32>, size: usize) -> Option<f64> {
    let mut histogram = vec![Complex(0.0, 0.0); size];
    let (mut total, mut squares) = (0.0, 0.0);
    for sample in samples {
        let Some(count) = histogram.get_mut(sample as usize) else {
            continue;
        };
        // Without this, the ends of the range would show up everywhere in the spectrum.
        let at = (f64::from(sample) + 0.5) / size as f64;
        let weight = 4.0 * at * (1.0 - at);
        let weight = weight * weight;
        count.0 += weight;
        total += weight;
        squares += weight * weight;
    }
    transform(&mut histogram);
    let power: Vec<_> = histogram[..=size / 2]
        .iter()
        .map(|value| value.0 * value.0 + value.1 * value.1)
        .collect();
    let highest = power[FIRST..].iter().copied().fold(0.0, f64::max);
    // Chance gives `squares` on average, and more than 25 times that about once in 10^11 cases.
    if highest < (25.0 * squares).max(0.01 * total * total) {
        return None;
    }
    // Multiples of the right position have peaks too, which are almost as high for a wide grid.
    let first = (FIRST..power.len()).find(|&at| power[at] >= 0.4 * highest)?;
    let mut at = first;
    while at + 1 < power.len() && power[at + 1] > power[at] {
        at += 1;
    }
    // A parabola through the peak and its neighbours.
    let height = |at: usize| power.get(at).map_or(0.0, |power| power.sqrt());
    let (left, middle, right) = (height(at - 1), height(at), height(at + 1));
    let bend = left - 2.0 * middle + right;
    let shift = if bend < 0.0 {
        0.5 * (left - right) / bend
    } else {
        0.0
    };
    Some((at as f64 + shift) / size as f64)
}

#[derive(Clone, Copy)]
struct Complex(f64, f64);

impl Complex {
    fn times(self, other: Self) -> Self {
        Self(
            self.0 * other.0 - self.1 * other.1,
            self.0 * other.1 + self.1 * other.0,
        )
    }
}

/// A fast Fourier transform. The length must be a power of two.
fn transform(values: &mut [Complex]) {
    let shift = usize::BITS - values.len().ilog2();
    for i in 0..values.len() {
        let reversed = i.reverse_bits() >> shift;
        if i < reversed {
            values.swap(i, reversed);
        }
    }
    // Sines and cosines differ between systems, but square roots do not.
    let mut turns = vec![Complex(1.0, 0.0)];
    let mut half_turn = Complex(-1.0, 0.0);
    let mut half = 1;
    while half < values.len() {
        for block in values.chunks_exact_mut(2 * half) {
            let (first, second) = block.split_at_mut(half);
            for ((a, b), &turn) in first.iter_mut().zip(second).zip(&turns) {
                let turned = b.times(turn);
                *b = Complex(a.0 - turned.0, a.1 - turned.1);
                *a = Complex(a.0 + turned.0, a.1 + turned.1);
            }
        }
        // The angle between two turns is halved.
        half_turn = if half == 1 {
            Complex(0.0, -1.0)
        } else {
            let cosine = ((1.0 + half_turn.0) / 2.0).sqrt();
            Complex(cosine, half_turn.1 / (2.0 * cosine))
        };
        turns = turns
            .iter()
            .flat_map(|&turn| [turn, turn.times(half_turn)])
            .collect();
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_becomes_one_peak() {
        for position in [0, 1, 5, 31, 63] {
            let mut values: Vec<_> = (0..64)
                .map(|i| {
                    let angle = std::f64::consts::TAU * f64::from(position * i) / 64.0;
                    Complex(angle.cos(), angle.sin())
                })
                .collect();
            transform(&mut values);
            for (i, value) in values.iter().enumerate() {
                let expected = if i == position as usize { 64.0 } else { 0.0 };
                assert!((value.0 - expected).abs() < 1e-9 && value.1.abs() < 1e-9);
            }
        }
    }
}
