//! Runs the hot loops with the best instructions of the processor.
//!
//! [`run`] compiles a [`Task`] once for every kind of processor. The compiler turns most loops into
//! good vector instructions. Only the loops that take most of the time are written by hand. All
//! versions must give exactly the same results.
//!
//! There are no hand-written versions for ARM64, where the compiler can always use NEON.

#![allow(unsafe_code)]

use crate::lanes::{F32s, Lanes};

/// Work that contains a hot loop.
///
/// `run` and the hot functions it calls need `#[inline(always)]`. Otherwise they are compiled
/// for the oldest supported processors.
pub trait Task {
    type Output;
    fn run<K: Kernels>(self, kernels: K) -> Self::Output;
}

/// Aligned, so that no vector crosses a cache line.
#[derive(Clone, Debug, PartialEq)]
#[repr(align(64))]
pub struct Weights(pub [f32; 16]);

pub trait Kernels: Copy {
    /// Adds `step * input` to each weight, then returns the sum of the new weights times the
    /// inputs that are two positions later.
    ///
    /// The products are added up in 16 separate sums, one for each position in [`Weights`]. Then
    /// the second half of the sums is added to the first half, until one is left.
    ///
    /// `inputs` has two elements more than there are weights.
    fn adapt(self, weights: &mut [Weights], inputs: &[f32], step: f32) -> f32;

    /// The sum of all weights times their samples, wrapped to 32 bits.
    fn sum(self, weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i32;

    /// The same, but exact. Samples have at most 24 bits, so it always fits.
    fn wide_sum(self, weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i64;
}

pub fn run<T: Task>(task: T) -> T::Output {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("bmi1")
        && is_x86_feature_detected!("bmi2")
        && is_x86_feature_detected!("lzcnt")
        && !tests_plain_version()
    {
        // SAFETY: the processor has all the features that the function needs.
        return unsafe { x86::run(task) };
    }
    task.run(Plain)
}

#[derive(Clone, Copy)]
struct Plain;

impl Kernels for Plain {
    #[inline(always)]
    fn adapt(self, weights: &mut [Weights], inputs: &[f32], step: f32) -> f32 {
        let taps = weights.len() * 16;
        let step = F32s::all(step);
        let mut sums = [F32s::all(0.0); 2];
        let now = inputs[..taps].as_chunks::<16>().0;
        let next = inputs[2..taps + 2].as_chunks::<16>().0;
        for ((Weights(weights), now), next) in weights.iter_mut().zip(now).zip(next) {
            let parts = weights.as_chunks_mut().0.iter_mut();
            let parts = parts.zip(now.as_chunks().0).zip(next.as_chunks().0);
            for (((weights, &now), &next), sum) in parts.zip(&mut sums) {
                let changed = Lanes(*weights) + step * Lanes(now);
                *weights = changed.0;
                *sum = *sum + changed * Lanes(next);
            }
        }
        let [a, b, c, d, e, f, g, h] = (sums[0] + sums[1]).0;
        ((a + e) + (c + g)) + ((b + f) + (d + h))
    }

    #[inline(always)]
    fn sum(self, weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i32 {
        let pairs = weights.0.iter().zip(samples.0);
        let pairs = pairs.chain(weights.1.iter().zip(samples.1));
        pairs.fold(0, |sum, (weight, sample)| {
            sum.wrapping_add(weight.wrapping_mul(*sample))
        })
    }

    #[inline(always)]
    fn wide_sum(self, weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i64 {
        let product = |(&weight, &sample): (&i32, &i32)| i64::from(weight) * i64::from(sample);
        let first: i64 = weights.0.iter().zip(samples.0).map(product).sum();
        let second: i64 = weights.1.iter().zip(samples.1).map(product).sum();
        first + second
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{Kernels, Task, Weights};
    use std::arch::x86_64::*;

    /// Exists only inside [`run`], so its functions can rely on the features enabled there.
    #[derive(Clone, Copy)]
    struct Avx2(());

    #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt")]
    pub fn run<T: Task>(task: T) -> T::Output {
        task.run(Avx2(()))
    }

    impl Kernels for Avx2 {
        #[inline(always)]
        fn adapt(self, weights: &mut [Weights], inputs: &[f32], step: f32) -> f32 {
            // SAFETY: an `Avx2` value exists only if the processor has the features.
            unsafe { adapt(weights, inputs, step) }
        }

        #[inline(always)]
        fn sum(self, weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i32 {
            // SAFETY: as above.
            unsafe { sum(weights, samples) }
        }

        #[inline(always)]
        fn wide_sum(
            self,
            weights: (&[i32; 32], &[i32; 16]),
            samples: (&[i32; 32], &[i32; 16]),
        ) -> i64 {
            // SAFETY: as above.
            unsafe { wide_sum(weights, samples) }
        }
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn load(numbers: &[i32; 8]) -> __m256i {
        // SAFETY: the array has exactly the size that is read.
        unsafe { _mm256_loadu_si256(numbers.as_ptr().cast()) }
    }

    /// The newest samples are added last, because they have only just been written.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn sum(weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i32 {
        let product = |weights: &[i32], samples: &[i32], part: usize| {
            let (weights, samples) = (weights.as_chunks().0, samples.as_chunks().0);
            _mm256_mullo_epi32(load(&weights[part]), load(&samples[part]))
        };
        let own = |part| product(weights.0, samples.0, part);
        let other = |part| product(weights.1, samples.1, part);
        let old = _mm256_add_epi32(_mm256_add_epi32(own(0), own(1)), own(2));
        let old = _mm256_add_epi32(old, other(0));
        let sums = _mm256_add_epi32(old, _mm256_add_epi32(own(3), other(1)));
        let high = _mm256_extracti128_si256::<1>(sums);
        let sums = _mm_add_epi32(_mm256_castsi256_si128(sums), high);
        let sums = _mm_add_epi32(sums, _mm_shuffle_epi32::<0b01_00_11_10>(sums));
        let sums = _mm_add_epi32(sums, _mm_shuffle_epi32::<0b10_11_00_01>(sums));
        _mm_cvtsi128_si32(sums)
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn wide_sum(weights: (&[i32; 32], &[i32; 16]), samples: (&[i32; 32], &[i32; 16])) -> i64 {
        let mut sums = _mm256_setzero_si256();
        for (weights, samples) in [
            (&weights.0[..], &samples.0[..]),
            (&weights.1[..], &samples.1[..]),
        ] {
            let parts = weights.as_chunks().0.iter().zip(samples.as_chunks().0);
            for (weights, samples) in parts {
                let (weights, samples) = (load(weights), load(samples));
                let even = _mm256_mul_epi32(weights, samples);
                let odd = _mm256_mul_epi32(
                    _mm256_srli_epi64::<32>(weights),
                    _mm256_srli_epi64::<32>(samples),
                );
                sums = _mm256_add_epi64(sums, _mm256_add_epi64(even, odd));
            }
        }
        let high = _mm256_extracti128_si256::<1>(sums);
        let sums = _mm_add_epi64(_mm256_castsi256_si128(sums), high);
        _mm_cvtsi128_si64(_mm_add_epi64(sums, _mm_unpackhi_epi64(sums, sums)))
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn adapt(weights: &mut [Weights], inputs: &[f32], step: f32) -> f32 {
        let taps = weights.len() * 16;
        let now = inputs[..taps].as_chunks::<8>().0;
        let next = inputs[2..taps + 2].as_chunks::<8>().0;
        let step = _mm256_set1_ps(step);
        let mut sums = [_mm256_setzero_ps(); 2];
        let inputs = now.as_chunks::<2>().0.iter().zip(next.as_chunks::<2>().0);
        for (Weights(weights), (now, next)) in weights.iter_mut().zip(inputs) {
            let weights = weights.as_chunks_mut::<8>().0;
            for part in 0..2 {
                // SAFETY: each array has exactly the size that is read or written.
                unsafe {
                    let change = _mm256_mul_ps(step, _mm256_loadu_ps(now[part].as_ptr()));
                    let weights = weights[part].as_mut_ptr();
                    let changed = _mm256_add_ps(_mm256_loadu_ps(weights), change);
                    _mm256_storeu_ps(weights, changed);
                    let product = _mm256_mul_ps(changed, _mm256_loadu_ps(next[part].as_ptr()));
                    sums[part] = _mm256_add_ps(sums[part], product);
                }
            }
        }
        let sums = _mm256_add_ps(sums[0], sums[1]);
        let high = _mm256_extractf128_ps::<1>(sums);
        let sums = _mm_add_ps(_mm256_castps256_ps128(sums), high);
        let sums = _mm_add_ps(sums, _mm_movehl_ps(sums, sums));
        _mm_cvtss_f32(_mm_add_ss(sums, _mm_movehdup_ps(sums)))
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
thread_local! {
    static PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(target_arch = "x86_64")]
fn tests_plain_version() -> bool {
    #[cfg(test)]
    return PLAIN.get();
    #[cfg(not(test))]
    false
}

/// Runs `work` without the instructions that only some processors have.
#[cfg(all(test, target_arch = "x86_64"))]
pub fn with_plain_version<T>(work: impl FnOnce() -> T) -> T {
    PLAIN.set(true);
    let result = work();
    PLAIN.set(false);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Adapt<'a>(&'a mut [Weights], &'a [f32], f32);

    impl Task for Adapt<'_> {
        type Output = f32;

        #[inline(always)]
        fn run<K: Kernels>(self, kernels: K) -> f32 {
            kernels.adapt(self.0, self.1, self.2)
        }
    }

    struct Sum<'a>(&'a [i32; 48], &'a [i32; 48]);

    impl Task for Sum<'_> {
        type Output = (i32, i64);

        #[inline(always)]
        fn run<K: Kernels>(self, kernels: K) -> (i32, i64) {
            let split = |numbers: &'_ [i32; 48]| {
                let (own, other) = numbers.split_at(32);
                (own.try_into().unwrap(), other.try_into().unwrap())
            };
            let ((a, b), (c, d)): (([i32; 32], [i32; 16]), _) = (split(self.0), split(self.1));
            let (weights, samples) = ((&a, &b), (&c, &d));
            (
                kernels.sum(weights, samples),
                kernels.wide_sum(weights, samples),
            )
        }
    }

    #[test]
    fn all_versions_sum_identically() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as i32
        };
        for _ in 0..2_000 {
            let weights = [0; 48].map(|_| noise());
            let samples = [0; 48].map(|_| noise() >> 8);
            let products = weights.iter().zip(&samples);
            let expected: i64 = products.map(|(&a, &b)| i64::from(a) * i64::from(b)).sum();
            let expected = (expected as i32, expected);
            assert_eq!(Sum(&weights, &samples).run(Plain), expected);
            assert_eq!(run(Sum(&weights, &samples)), expected);
        }
    }

    #[test]
    fn all_versions_adapt_identically() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state as i32 >> 8) as f32
        };
        for round in 0..2_000 {
            let blocks = round % 9;
            let size = [1.0, 1e-9, 1e9][round % 3];
            let mut weights: Vec<_> = (0..blocks)
                .map(|_| Weights([0; 16].map(|_: i32| noise() * size)))
                .collect();
            let inputs: Vec<_> = (0..blocks * 16 + 2).map(|_| noise()).collect();
            let step = noise() * size / 1e6;
            let mut expected = weights.clone();
            let sum = Plain.adapt(&mut expected, &inputs, step);
            let actual = run(Adapt(&mut weights, &inputs, step));
            assert_eq!(actual.to_bits(), sum.to_bits());
            assert_eq!(weights, expected);
        }
    }
}
