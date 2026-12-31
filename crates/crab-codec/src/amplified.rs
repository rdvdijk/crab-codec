//! Undoing an amplification, for channels that skip sample values because of one.
//!
//! Making audio louder and rounding the result to whole numbers leaves gaps between the possible
//! values. The numbers from before are smaller, and just as easy to predict. The decoder amplifies
//! them again. Where that does not give the original sample, for example because the program that
//! did it cut off a peak, a correction is stored.

use crate::coder::Coder;
use crate::fit::log2;
use crate::gain::{self, Grid, Peak};
use crate::probability::Probability;

/// How much a channel was amplified, and how the results were rounded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gain {
    pub method: Method,
    pub factor: f64,
    /// Added before rounding, because audio is often not exactly around 0.
    pub offset: f32,
}

/// Programs calculate in different ways, which can change the lowest bit of a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Method {
    /// Calculates with 32-bit floating-point numbers instead of 64-bit ones.
    pub single: bool,
    /// Full scale became the largest positive sample, instead of one more than that.
    pub reduced: bool,
    pub rounding: Rounding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    TowardsZero,
    Nearest,
    Down,
}

impl Rounding {
    const ALL: [Self; 3] = [Self::TowardsZero, Self::Nearest, Self::Down];

    /// What this adds to positive samples on average.
    fn bias(self) -> f64 {
        match self {
            Self::Nearest => 0.0,
            Self::TowardsZero | Self::Down => -0.5,
        }
    }
}

impl Method {
    /// In the order of preference.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..12).filter_map(Self::from_number)
    }

    fn from_number(number: u32) -> Option<Self> {
        Some(Self {
            single: number & 1 == 1,
            reduced: number & 2 == 2,
            rounding: match number >> 2 {
                0 => Rounding::TowardsZero,
                1 => Rounding::Nearest,
                2 => Rounding::Down,
                _ => return None,
            },
        })
    }

    fn number(self) -> u32 {
        (self.rounding as u32) << 2 | u32::from(self.reduced) << 1 | u32::from(self.single)
    }
}

impl Gain {
    /// The gain that gives a grid, which starts where `method` puts it.
    fn on(grid: &Grid, method: Method, limit: i64) -> Self {
        let gain = Self {
            method,
            factor: grid.step,
            offset: 0.0,
        };
        let scale = gain.amplifier(limit).scale;
        Self {
            factor: grid.step / scale,
            ..gain
        }
    }

    fn with_offset(grid: &Grid, single: bool, rounding: Rounding) -> Self {
        let offset = grid.start - rounding.bias();
        let steps = offset / grid.step;
        let steps = (steps + if steps < 0.0 { -0.5 } else { 0.5 }) as i32;
        Self {
            method: Method {
                single,
                reduced: false,
                rounding,
            },
            factor: grid.step,
            offset: (offset - f64::from(steps) * grid.step) as f32,
        }
    }

    pub const MAX_FACTOR: f64 = 65_536.0;

    /// Codes the gain. The decoder passes `None`, and gets `None` back if the input is invalid.
    pub fn code(coder: &mut impl Coder, known: Option<&Self>) -> Option<Self> {
        let method = coder.raw(known.map_or(0, |known| known.method.number()), 4);
        let bits = known.map_or(0, |known| known.factor.to_bits());
        let high = coder.raw((bits >> 32) as u32 >> 16, 16);
        let middle = coder.raw((bits >> 24) as u32, 24);
        let low = coder.raw(bits as u32, 24);
        let bits = u64::from(high) << 48 | u64::from(middle) << 24 | u64::from(low);
        let offset = known.map_or(0, |known| known.offset.to_bits());
        let offset = coder.raw(offset >> 16, 16) << 16 | coder.raw(offset, 16);
        let gain = Self {
            method: Method::from_number(method)?,
            factor: f64::from_bits(bits),
            offset: f32::from_bits(offset),
        };
        gain.is_valid().then_some(gain)
    }

    fn is_valid(&self) -> bool {
        self.factor > 1.0
            && self.factor <= Self::MAX_FACTOR
            && f64::from(self.offset).abs() <= self.factor
    }

    pub fn amplifier(&self, limit: i64) -> Amplifier {
        let full_scale = limit as f64;
        let scale = full_scale - f64::from(u8::from(self.method.reduced));
        Amplifier {
            gain: *self,
            single_factor: self.factor as f32,
            // Exact, because `limit` is a power of two.
            scale: scale / full_scale,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Amplifier {
    gain: Gain,
    single_factor: f32,
    scale: f64,
}

/// What a number most likely became.
pub struct Amplified {
    pub value: i64,
    /// How near the exact result was to the next value, from 0 to 15.
    fraction: usize,
}

impl Amplifier {
    #[inline(always)]
    pub fn amplify(&self, number: i32) -> Amplified {
        let exact = if self.gain.method.single {
            f64::from(number as f32 * self.single_factor * self.scale as f32)
        } else {
            f64::from(number) * self.gain.factor * self.scale
        };
        let exact = exact + f64::from(self.gain.offset);
        let rounding = self.gain.method.rounding;
        let size = match rounding {
            Rounding::TowardsZero => exact.abs(),
            Rounding::Nearest => exact.abs() + 0.5,
            Rounding::Down => exact,
        };
        let mut value = size as i64;
        if value as f64 > size {
            value -= 1;
        }
        // Rounding can make the difference 1.
        let fraction = (((size - value as f64) * 16.0) as usize).min(FRACTIONS - 1);
        if rounding != Rounding::Down && exact < 0.0 {
            value = -value;
        }
        Amplified { value, fraction }
    }

    /// The number that most likely became this sample.
    #[inline(always)]
    pub fn number(&self, sample: i32) -> i32 {
        let guess = f64::from(sample) - f64::from(self.gain.offset);
        let guess = guess / (self.gain.factor * self.scale);
        let guess = (guess + if guess < 0.0 { -0.5 } else { 0.5 }) as i32;
        let distance = |number| (self.amplify(number).value - i64::from(sample)).unsigned_abs();
        let mut best = (distance(guess), guess);
        // The results of other numbers are too far away to be nearer.
        if (2 * best.0 + 2) as f64 <= self.gain.factor {
            return guess;
        }
        for number in [guess - 1, guess + 1] {
            if best.0 == 0 {
                break;
            }
            best = best.min((distance(number), number));
        }
        best.1
    }
}

const FRACTIONS: usize = 16;
const LEVELS: usize = 13;

/// Codes how samples differ from what the amplifier gives.
pub struct Corrections {
    /// Whether a window has corrections at all. Most have none.
    any: Probability,
    /// Results near the next value are the ones that another way of calculating changes, and the
    /// more so for large numbers.
    needed: [[Probability; FRACTIONS]; LEVELS],
    negative: Probability,
    longer: [Probability; 24],
}

impl Corrections {
    pub fn new() -> Self {
        Self {
            any: Probability::EVEN,
            needed: [[Probability::EVEN; FRACTIONS]; LEVELS],
            negative: Probability::EVEN,
            longer: [Probability::EVEN; 24],
        }
    }

    /// Codes whether the next window has corrections. Without them, [`Self::code`] is not needed.
    pub fn code_any(&mut self, coder: &mut impl Coder, any: bool) -> bool {
        self.any.code(coder, any)
    }

    /// `correction` is what to add to `amplified`, which is what `number` became.
    #[inline(always)]
    pub fn code(
        &mut self,
        coder: &mut impl Coder,
        number: i32,
        amplified: &Amplified,
        correction: i32,
    ) -> i32 {
        let level = (32 - number.unsigned_abs().leading_zeros()) as usize / 2;
        let needed = &mut self.needed[level][amplified.fraction];
        if !needed.code(coder, correction != 0) {
            return 0;
        }
        let negative = self.negative.code(coder, correction < 0);
        let size = correction.unsigned_abs();
        let known_bits = size.checked_ilog2().unwrap_or(0) as usize;
        let mut bits = 0;
        while bits < self.longer.len() && self.longer[bits].code(coder, bits < known_bits) {
            bits += 1;
        }
        let size = 1 << bits | coder.raw(size, bits as u32) as i32;
        if negative { -size } else { size }
    }
}

/// A gain that is likely to be worthwhile, and roughly what it does to each sample, in bits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub gain: Gain,
    /// How much smaller the sample becomes, including `cost`.
    saved: f64,
    /// The size of the corrections.
    cost: f64,
}

impl Found {
    /// Whether it is certain that the channel was amplified like this, and only once. Chance does
    /// not make almost all samples fit. After several amplifications, more values are missing than
    /// one factor explains.
    ///
    /// `missing` is how many bits smaller the samples become without the values that are not used.
    pub fn is_certain(&self, missing: f64) -> bool {
        self.cost < 0.05 && missing < self.saved + 0.1
    }

    /// Whether hardly any sample needs a correction.
    fn is_exact(&self) -> bool {
        self.cost < 0.002
    }
}

/// Finds out whether a channel was amplified, if undoing that is likely to be worthwhile.
///
/// The samples are in `-limit..limit`. See [`Found::is_certain`] for `missing`.
///
/// There can be two answers: a factor of more than 2, and one of less. Only a comparison of the
/// compressed sizes can tell them apart.
pub fn find(
    samples: impl Iterator<Item = i32> + Clone,
    limit: i64,
    missing: f64,
) -> [Option<Found>; 2] {
    /// A wrong factor also seems to save up to about this number of bits, because corrections are
    /// never larger than half a step.
    const DOUBT: f64 = 0.8;

    let Some(peak) = gain::find_peak(samples.clone()) else {
        return [None; 2];
    };
    // Silence fits every factor, and does not become smaller.
    let samples: Vec<_> = samples.filter(|&sample| sample != 0).collect();
    let steps = peak.steps();
    let large = find_near(&samples, &peak, steps[0], limit);
    let is_clear = |large: &Found| {
        let doubt = if large.is_certain(missing) {
            0.0
        } else {
            DOUBT
        };
        large.saved > log2(steps[1]) + doubt
    };
    if large.as_ref().is_some_and(is_clear) {
        return [large, None];
    }
    // Always fits if the large factor does, so that is not a reason to prefer it.
    let small = find_near(&samples, &peak, steps[1], limit);
    match (large, small) {
        (Some(large), Some(small)) if large.saved > small.saved + DOUBT => [Some(large), None],
        (Some(large), Some(small)) if small.saved > large.saved + DOUBT => [None, Some(small)],
        both => both.into(),
    }
}

/// Samples that are enough to tell factors apart, and methods.
const FEW: usize = 1 << 8;
const MANY: usize = 1 << 12;

fn find_near(samples: &[i32], peak: &Peak, step: f64, limit: i64) -> Option<Found> {
    let search = Search { samples, limit };
    let without_offset = search.without_offset(peak, step);
    // Most programs add no offset.
    if without_offset.is_some_and(|found| found.is_exact()) {
        return without_offset;
    }
    search.with_offset(peak, step, without_offset)
}

/// Compares gains by what they save for some of the samples.
struct Search<'a> {
    samples: &'a [i32],
    limit: i64,
}

impl Search<'_> {
    fn without_offset(&self, peak: &Peak, step: f64) -> Option<Found> {
        /// The corrections of a gain that most samples do not fit take more bits than this.
        const MOST_FIT: f64 = 1.5;

        let grids = [Rounding::Down.bias(), Rounding::Nearest.bias()]
            .map(|start| gain::fixed_grid(self.samples, peak, step, start));
        let on_grids = |method| {
            let grids = grids.iter();
            grids.map(move |grid| Gain::on(grid, method, self.limit))
        };
        let likely = self.best(Method::all().flat_map(on_grids), FEW, None)?.gain;
        let grid = self.grid(&likely).fit_step(self.samples);
        let measured = Gain::on(&grid, likely.method, self.limit);
        let cost = try_gain(measured, self.some(FEW), self.limit, f64::NEG_INFINITY)?.cost;
        // The variants only matter if most samples fit.
        if cost < MOST_FIT {
            self.best(self.variants(&grid, likely.method.rounding), MANY, None)
        } else {
            self.best([measured].into_iter(), MANY, None)
        }
    }

    /// Gains that differ too little to tell them apart with a few samples.
    ///
    /// The rounding changes half of the samples, so it is certain. The rest changes only a few.
    fn variants(&self, grid: &Grid, rounding: Rounding) -> impl Iterator<Item = Gain> {
        let methods = Method::all().filter(move |method| method.rounding == rounding);
        methods.flat_map(move |method| {
            let gain = Gain::on(grid, method, self.limit);
            // Programs often keep a 32-bit factor. The measured one can be slightly wrong.
            let single = (gain.factor as f32).to_bits();
            let near = [single, single - 1, single + 1, single - 2, single + 2];
            let near = near.map(|bits| f32::from_bits(bits).into());
            near.into_iter()
                .chain([gain.factor])
                .map(move |factor| Gain { factor, ..gain })
        })
    }

    /// Returns `without_offset` if no gain with an offset is better.
    fn with_offset(&self, peak: &Peak, step: f64, without_offset: Option<Found>) -> Option<Found> {
        let grid = gain::free_grid(self.samples, peak, step);
        let gains = Rounding::ALL.map(|rounding| Gain::with_offset(&grid, false, rounding));
        let Some(likely) = self.best(gains.into_iter(), FEW, None) else {
            return without_offset;
        };
        let grid = self.grid(&likely.gain).fit(self.samples);
        let rounding = likely.gain.method.rounding;
        let gains = [false, true].map(|single| Gain::with_offset(&grid, single, rounding));
        self.best(gains.into_iter(), MANY, without_offset)
    }

    /// The best of `gains` and `best`, for about `count` samples.
    fn best(
        &self,
        gains: impl Iterator<Item = Gain>,
        count: usize,
        mut best: Option<Found>,
    ) -> Option<Found> {
        /// The least number of bits that each sample has to become smaller.
        const WORTHWHILE: f64 = 0.1;
        /// Less is not a reason to prefer a gain that comes later.
        const CLEARLY: f64 = 1e-5;

        for gain in gains.filter(Gain::is_valid) {
            let least = best.map_or(WORTHWHILE, |best| best.saved) + CLEARLY;
            best = try_gain(gain, self.some(count), self.limit, least).or(best);
        }
        best
    }

    fn some(&self, count: usize) -> impl ExactSizeIterator<Item = &i32> {
        let step = self.samples.len().div_ceil(count);
        self.samples.iter().step_by(step)
    }

    fn grid(&self, gain: &Gain) -> Grid {
        Grid {
            step: gain.factor * gain.amplifier(self.limit).scale,
            start: f64::from(gain.offset) + gain.method.rounding.bias(),
        }
    }
}

/// Returns `None` if this saves at most `least` bits for each sample.
fn try_gain<'a>(
    gain: Gain,
    samples: impl ExactSizeIterator<Item = &'a i32>,
    limit: i64,
    least: f64,
) -> Option<Found> {
    let count = samples.len() as f64;
    // Whether there is a correction.
    let entropy = |part: f64| {
        if part > 0.0 {
            part * log2(count / part)
        } else {
            0.0
        }
    };
    let choices = |corrected: f64| entropy(corrected) + entropy(count - corrected);

    let amplifier = gain.amplifier(limit);
    let without_corrections = log2(gain.factor * amplifier.scale);
    let most = (without_corrections - least) * count;
    let (mut corrected, mut cost) = (0.0, 0.0);
    for &sample in samples {
        let number = amplifier.number(sample);
        let correction = amplifier.amplify(number).value - i64::from(sample);
        if let Some(bits) = correction.unsigned_abs().checked_ilog2() {
            corrected += 1.0;
            cost += 1.0 + 1.5 * f64::from(bits);
            // The choices only get cheaper again if almost all other samples need a correction.
            if cost + choices(corrected).min(count - corrected) >= most {
                return None;
            }
        }
    }
    let cost = (cost + choices(corrected)) / count;
    let saved = without_corrections - cost;
    (saved > least).then_some(Found { gain, saved, cost })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::{RangeDecoder, RangeEncoder};
    use crab_test_signals::Noise;
    use std::iter;

    const LIMIT: i64 = 1 << 23;

    /// Many quiet samples and a few loud ones, as in music.
    fn numbers(bits: u32) -> Vec<i32> {
        let mut noise = Noise::new(3);
        (0..60_000)
            .map(|i| noise.sample(bits - i % 4) + noise.sample(bits - 3))
            .collect()
    }

    fn amplify(numbers: &[i32], gain: Gain) -> Vec<i32> {
        let amplifier = gain.amplifier(LIMIT);
        let sample = |&number| amplifier.amplify(number).value.clamp(-LIMIT, LIMIT - 1) as i32;
        numbers.iter().map(sample).collect()
    }

    fn corrections(samples: &[i32], gain: Gain) -> usize {
        let amplifier = gain.amplifier(LIMIT);
        let is_wrong = |&&sample: &&i32| {
            amplifier.amplify(amplifier.number(sample)).value != i64::from(sample)
        };
        samples.iter().filter(is_wrong).count()
    }

    #[test]
    fn every_method_is_found() {
        let numbers = numbers(20);
        for method in Method::all() {
            for factor in [1.412_537_5_f32, 1.9, 3.162_277_7, 7.25] {
                let factor = factor.into();
                let samples = amplify(
                    &numbers,
                    Gain {
                        method,
                        factor,
                        offset: 0.0,
                    },
                );
                let found = find(samples.iter().copied(), LIMIT, 0.0);
                let found = found
                    .into_iter()
                    .flatten()
                    .map(|found| found.gain)
                    .find(|gain| (gain.factor - factor).abs() < 1e-6);
                let found = found.unwrap_or_else(|| panic!("{method:?} {factor}"));
                let wrong = corrections(&samples, found);
                assert!(wrong < 600, "{method:?} {factor}: {found:?} {wrong}");
            }
        }
    }

    #[test]
    fn audio_with_fewer_bits_is_found() {
        let method = Method::from_number(4).unwrap();
        for factor in [40.7, 181.02, 362.1] {
            let samples = amplify(
                &numbers(14),
                Gain {
                    method,
                    factor,
                    offset: 0.0,
                },
            );
            let [found, _] = find(samples.iter().copied(), LIMIT, 0.0);
            let found = found.unwrap().gain;
            assert!(
                (found.factor / factor - 1.0).abs() < 1e-5,
                "{found:?} {factor}"
            );
        }
    }

    #[test]
    fn an_offset_is_found() {
        for rounding in Rounding::ALL {
            let method = Method {
                single: false,
                reduced: false,
                rounding,
            };
            let (factor, offset) = (2.818_382_931, 0.3);
            let gain = Gain {
                method,
                factor,
                offset,
            };
            let samples = amplify(&numbers(20), gain);
            let found = find(samples.iter().copied(), LIMIT, 0.0);
            let found = found.into_iter().flatten();
            let wrong = found.map(|found| corrections(&samples, found.gain)).min();
            assert!(
                wrong.is_some_and(|wrong| wrong < 3_000),
                "{rounding:?} {wrong:?}"
            );
        }
    }

    #[test]
    fn other_audio_is_left_alone() {
        for bits in [12, 18, 23] {
            assert_eq!(find(numbers(bits).into_iter(), LIMIT, 0.0), [None; 2]);
        }
        assert_eq!(find([0; 50_000].into_iter(), LIMIT, 0.0), [None; 2]);
        let quieter = numbers(23).into_iter().map(|number| number / 3);
        assert_eq!(find(quieter, LIMIT, 0.0), [None; 2]);
    }

    /// Silence fits every factor, but does not become smaller.
    #[test]
    fn silence_is_no_reason_to_change_music() {
        let mut noise = Noise::new(7);
        let music: Vec<_> = (0..40_000)
            .map(|i| match i % 16 {
                0 => noise.sample(16) / 1000 * 1000,
                _ => noise.sample(20),
            })
            .collect();
        let silence = iter::repeat_n(0, 200_000);
        assert!(gain::find_peak(music.iter().copied()).is_some());
        assert_eq!(find(silence.chain(music), LIMIT, 0.0), [None; 2]);
    }

    #[test]
    fn every_sample_comes_back() {
        let extremes = [0, 1, -1, 2, -2, 5_000, -5_000, 8_388_607, -8_388_608];
        let samples: Vec<_> = extremes.into_iter().chain(numbers(23)).collect();
        for method in Method::all() {
            for (factor, offset) in [
                (1.000_001, 0.0),
                (1.5, -1.5),
                (3.3, 0.87),
                (65_536.0, 9_000.5),
            ] {
                let gain = Gain {
                    method,
                    factor,
                    offset,
                };
                let amplifier = gain.amplifier(LIMIT);
                let mut encoder = RangeEncoder::new(Vec::new());
                Gain::code(&mut encoder, Some(&gain));
                let mut corrections = Corrections::new();
                for &sample in &samples {
                    let number = amplifier.number(sample);
                    assert!((-LIMIT..LIMIT).contains(&number.into()));
                    let amplified = amplifier.amplify(number);
                    let correction = (i64::from(sample) - amplified.value) as i32;
                    corrections.code(&mut encoder, number, &amplified, correction);
                }
                let bytes = encoder.finish();

                let mut decoder = RangeDecoder::new(&bytes);
                assert_eq!(Gain::code(&mut decoder, None), Some(gain));
                let mut corrections = Corrections::new();
                for &sample in &samples {
                    let number = amplifier.number(sample);
                    let amplified = amplifier.amplify(number);
                    let correction = corrections.code(&mut decoder, number, &amplified, 0);
                    assert_eq!(amplified.value + i64::from(correction), sample.into());
                }
            }
        }
    }
}
