//! Finding the factor by which audio was amplified.
//!
//! The sample values of such audio lie on a grid. Its spacing is the factor, and shows as a peak in
//! the spectrum of the histogram of the values.

/// Fewer samples say too little about the grid.
const ENOUGH: usize = 600;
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

/// The factors that a peak can stand for.
///
/// Samples that were rounded down are half a step below the grid on average, and others are not.
pub fn possible_factors(samples: &[i32], peak: &Peak) -> Vec<f64> {
    let mut factors = Vec::new();
    let largest = samples.iter().copied().max().unwrap_or(0) as usize;
    for frequency in [peak.frequency, 1.0 - peak.frequency] {
        for offset in [0.5, 0.0] {
            let mut factor = 1.0 / frequency;
            let mut range = peak.range;
            // A larger range gives a more exact factor, but needs a good one to start with.
            loop {
                let near = samples
                    .iter()
                    .copied()
                    .filter(|&s| s > 0 && s as usize <= range);
                factor = refine(near.take(MEASURED), factor, offset);
                if range >= largest {
                    break;
                }
                range *= 4;
            }
            factors.push(factor);
        }
    }
    factors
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
        if below >= ENOUGH && size >= SMALLEST {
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

/// The factor that fits best, if `factor` is almost right. Uses only the positive samples, which
/// are `offset` below the grid on average.
pub fn refine(samples: impl Iterator<Item = i32>, factor: f64, offset: f64) -> f64 {
    let (mut products, mut squares) = (0.0, 0.0);
    let inverse = 1.0 / factor;
    for sample in samples.filter(|&sample| sample > 0) {
        let sample = f64::from(sample) + offset;
        let number = f64::from((sample * inverse + 0.5) as i32);
        products += sample * number;
        squares += number * number;
    }
    products / squares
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
