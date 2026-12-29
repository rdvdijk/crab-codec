//! Undoing an amplification, for channels that skip sample values because of one.
//!
//! Making audio louder and rounding the result to whole numbers leaves gaps between the possible
//! values. The numbers from before are smaller, and just as easy to predict. The decoder amplifies
//! them again. Where that does not give the original sample, for example because the program that
//! did it cut off a peak, a correction is stored.

use crate::coder::Coder;
use crate::fit::log2;
use crate::gain;
use crate::probability::Probability;

/// How much a channel was amplified, and how the results were rounded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gain {
    pub method: Method,
    pub factor: f64,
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
    /// How far positive samples are below the exact result on average.
    fn offset(self) -> f64 {
        match self {
            Self::Nearest => 0.0,
            Self::TowardsZero | Self::Down => 0.5,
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
    pub const MAX_FACTOR: f64 = 1024.0;

    /// Codes the gain. The decoder passes `None`, and gets `None` back if the input is invalid.
    pub fn code(coder: &mut impl Coder, known: Option<&Self>) -> Option<Self> {
        let method = coder.raw(known.map_or(0, |known| known.method.number()), 4);
        let bits = known.map_or(0, |known| known.factor.to_bits());
        let high = coder.raw((bits >> 32) as u32 >> 16, 16);
        let middle = coder.raw((bits >> 24) as u32, 24);
        let low = coder.raw(bits as u32, 24);
        let bits = u64::from(high) << 48 | u64::from(middle) << 24 | u64::from(low);
        let gain = Self {
            method: Method::from_number(method)?,
            factor: f64::from_bits(bits),
        };
        gain.is_valid().then_some(gain)
    }

    fn is_valid(&self) -> bool {
        self.factor > 1.0 && self.factor <= Self::MAX_FACTOR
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
        let guess = f64::from(sample) / (self.gain.factor * self.scale);
        let guess = (guess + f64::from(sample.signum()) * 0.5) as i32;
        let distance = |number| (self.amplify(number).value - i64::from(sample)).unsigned_abs();
        let mut best = (distance(guess), guess);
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

/// Finds out whether a channel was amplified, if undoing that is likely to be worthwhile.
///
/// The samples are in `-limit..limit`.
pub fn find(samples: impl Iterator<Item = i32> + Clone, limit: i64) -> Option<Gain> {
    /// The least number of bits that each sample has to become smaller.
    const WORTHWHILE: f64 = 0.1;
    /// Less is not a reason to prefer a gain that comes later.
    const CLEARLY: f64 = 1e-5;
    /// Samples that are enough to tell factors apart, and methods.
    const FEW: usize = 1 << 8;
    const MANY: usize = 1 << 12;

    let peak = gain::find_peak(samples.clone())?;
    // Silence fits every factor, and does not become smaller.
    let samples: Vec<_> = samples.filter(|&sample| sample != 0).collect();
    let some = |count| {
        samples
            .iter()
            .copied()
            .step_by(samples.len().div_ceil(count))
    };
    let best = |gains: &mut dyn Iterator<Item = Gain>, count| {
        let mut best = (WORTHWHILE, None);
        for gain in gains.filter(Gain::is_valid) {
            let saved = saved_bits(&gain, some(count), limit);
            if saved > best.0 + CLEARLY {
                best = (saved, Some(gain));
            }
        }
        best.1
    };

    let with_method = |method, measured: f64| {
        let factor = measured;
        measured / Gain { method, factor }.amplifier(limit).scale
    };

    let factors = gain::possible_factors(&samples, &peak);
    let mut gains = Method::all().flat_map(|method| {
        let gain = move |&measured| Gain {
            method,
            factor: with_method(method, measured),
        };
        factors.iter().map(gain)
    });
    let likely = best(&mut gains, FEW)?;
    let rounding = likely.method.rounding;
    let measured = likely.factor * likely.amplifier(limit).scale;
    let measured = gain::refine(samples.iter().copied(), measured, rounding.offset());

    // The rounding changes half of the samples, so it is certain. The rest changes only a few.
    let methods = Method::all().filter(|method| method.rounding == rounding);
    let mut gains = methods.flat_map(|method| {
        let factor = with_method(method, measured);
        // Programs often keep a 32-bit factor. The measured one can be slightly wrong.
        let single = (factor as f32).to_bits();
        let near = [single, single - 1, single + 1, single - 2, single + 2];
        let near = near.map(|bits| f32::from_bits(bits).into());
        near.into_iter()
            .chain([factor])
            .map(move |factor| Gain { method, factor })
    });
    best(&mut gains, MANY)
}

/// Roughly how many bits of each sample are saved.
fn saved_bits(gain: &Gain, samples: impl Iterator<Item = i32>, limit: i64) -> f64 {
    let amplifier = gain.amplifier(limit);
    let (mut count, mut corrected) = (0.0, 0.0);
    for sample in samples {
        count += 1.0;
        let number = amplifier.number(sample);
        if amplifier.amplify(number).value != i64::from(sample) {
            corrected += 1.0;
        }
    }
    let saved = log2(gain.factor * amplifier.scale);
    if corrected == 0.0 {
        return saved;
    }
    // Whether there is a correction, its sign, and its size.
    let share = corrected / count;
    saved - share * (1.5 - log2(share) + 1.0 + saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::{RangeDecoder, RangeEncoder};
    use crab_test_signals::Noise;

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
                let samples = amplify(&numbers, Gain { method, factor });
                let found = find(samples.iter().copied(), LIMIT);
                let found = found.unwrap_or_else(|| panic!("{method:?} {factor}"));
                assert!((found.factor - factor).abs() < 1e-6, "{found:?} {factor}");
                let wrong = corrections(&samples, found);
                assert!(wrong < 600, "{method:?} {factor}: {found:?} {wrong}");
            }
        }
    }

    #[test]
    fn audio_with_fewer_bits_is_found() {
        let method = Method::from_number(4).unwrap();
        for factor in [40.7, 181.02, 362.1] {
            let samples = amplify(&numbers(14), Gain { method, factor });
            let found = find(samples.iter().copied(), LIMIT).unwrap();
            assert!(
                (found.factor / factor - 1.0).abs() < 1e-5,
                "{found:?} {factor}"
            );
        }
    }

    #[test]
    fn other_audio_is_left_alone() {
        for bits in [12, 18, 23] {
            assert_eq!(find(numbers(bits).into_iter(), LIMIT), None);
        }
        assert_eq!(find([0; 50_000].into_iter(), LIMIT), None);
        let mostly_silent = numbers(16).into_iter().enumerate().map(|(i, number)| {
            let is_silent = i < 50_000;
            if is_silent {
                0
            } else {
                number / 40 * 40 + number % 7
            }
        });
        assert_eq!(find(mostly_silent, LIMIT), None);
        let quieter = numbers(23).into_iter().map(|number| number / 3);
        assert_eq!(find(quieter, LIMIT), None);
    }

    #[test]
    fn every_sample_comes_back() {
        let extremes = [0, 1, -1, 2, -2, 5_000, -5_000, 8_388_607, -8_388_608];
        let samples: Vec<_> = extremes.into_iter().chain(numbers(23)).collect();
        for method in Method::all() {
            for factor in [1.000_001, 1.5, 3.3, 1024.0] {
                let gain = Gain { method, factor };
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
