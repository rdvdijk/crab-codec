//! Runs the hot loops with the best instructions of the processor.
//!
//! [`run`] compiles a [`Task`] once for every kind of processor. Only the loop that takes most of
//! the time is written by hand. All versions must give exactly the same results.
//!
//! There is no hand-written version for ARM64, where the compiler can always use NEON.

#![allow(unsafe_code)]

/// Work that contains a hot loop.
///
/// `run` and the hot functions it calls need `#[inline(always)]`. Otherwise they are compiled
/// for the oldest supported processors.
pub trait Task {
    type Output;
    fn run<K: Kernels>(self, kernels: K) -> Self::Output;
}

/// Aligned, so that no vector crosses a cache line.
#[derive(Clone)]
#[repr(align(64))]
pub struct Weights(pub [i32; 16]);

pub trait Kernels: Copy {
    /// Adds `(factor * input + rounding) >> shift` to each weight, then returns the sum of the
    /// high halves of the weights times the inputs that are one position later. Sums wrap.
    ///
    /// `inputs` has one element more than there are weights. `factor` fits in 16 bits.
    fn adapt(self, weights: &mut [Weights], inputs: &[i16], factor: i32, shift: u32) -> i32;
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
    fn adapt(self, weights: &mut [Weights], inputs: &[i16], factor: i32, shift: u32) -> i32 {
        let rounding = (1 << shift) >> 1;
        let taps = weights.len() * 16;
        let (now, next) = (&inputs[..taps], &inputs[1..=taps]);
        let mut sum = 0_i32;
        let weights = weights.iter_mut().flat_map(|weights| &mut weights.0);
        for ((weight, &now), &next) in weights.zip(now).zip(next) {
            let change = (factor * i32::from(now) + rounding) >> shift;
            *weight = weight.wrapping_add(change);
            sum = sum.wrapping_add((*weight >> 16) * i32::from(next));
        }
        sum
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
        fn adapt(self, weights: &mut [Weights], inputs: &[i16], factor: i32, shift: u32) -> i32 {
            // SAFETY: an `Avx2` value exists only if the processor has the features.
            unsafe { adapt(weights, inputs, factor, shift) }
        }
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn adapt(weights: &mut [Weights], inputs: &[i16], factor: i32, shift: u32) -> i32 {
        let taps = weights.len() * 16;
        let now = inputs[..taps].as_chunks::<16>().0;
        let next = inputs[1..=taps].as_chunks::<16>().0;
        let factor = _mm256_set1_epi16(factor as i16);
        let rounding = _mm256_set1_epi32((1 << shift) >> 1);
        let shift = _mm256_set1_epi32(shift as i32);

        let mut sum = _mm256_setzero_si256();
        for ((weights, now), next) in weights.iter_mut().zip(now).zip(next) {
            let now = load_for_unpacking(now);
            let low = _mm256_mullo_epi16(now, factor);
            let high = _mm256_mulhi_epi16(now, factor);
            let change = |product| _mm256_srav_epi32(_mm256_add_epi32(product, rounding), shift);

            // SAFETY: the pointers cover the two halves of the 16 weights and are aligned.
            let (first, second) = unsafe {
                let first = weights.0.as_mut_ptr().cast::<__m256i>();
                let second = first.add(1);
                let sums = (
                    _mm256_add_epi32(
                        _mm256_load_si256(first),
                        change(_mm256_unpacklo_epi16(low, high)),
                    ),
                    _mm256_add_epi32(
                        _mm256_load_si256(second),
                        change(_mm256_unpackhi_epi16(low, high)),
                    ),
                );
                _mm256_store_si256(first, sums.0);
                _mm256_store_si256(second, sums.1);
                sums
            };
            let weights = _mm256_packs_epi32(
                _mm256_srai_epi32::<16>(first),
                _mm256_srai_epi32::<16>(second),
            );
            let products = _mm256_madd_epi16(weights, load_for_unpacking(next));
            sum = _mm256_add_epi32(sum, products);
        }

        let sum = _mm_add_epi32(
            _mm256_castsi256_si128(sum),
            _mm256_extracti128_si256::<1>(sum),
        );
        let sum = _mm_add_epi32(sum, _mm_shuffle_epi32::<0b01_00_11_10>(sum));
        let sum = _mm_add_epi32(sum, _mm_shuffle_epi32::<0b10_11_00_01>(sum));
        _mm_cvtsi128_si32(sum)
    }

    /// Swaps the middle quarters, because unpacking and packing work on each half separately.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn load_for_unpacking(values: &[i16; 16]) -> __m256i {
        // SAFETY: the array has exactly the size that is read.
        let values = unsafe { _mm256_loadu_si256(values.as_ptr().cast()) };
        _mm256_permute4x64_epi64::<0b11_01_10_00>(values)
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

    struct Adapt<'a>(&'a mut [Weights], &'a [i16], i32, u32);

    impl Task for Adapt<'_> {
        type Output = i32;

        #[inline(always)]
        fn run<K: Kernels>(self, kernels: K) -> i32 {
            kernels.adapt(self.0, self.1, self.2, self.3)
        }
    }

    #[test]
    fn all_versions_adapt_identically() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as i32
        };
        for round in 0..2_000 {
            let blocks = 1 + round % 9;
            let extreme = round % 5 == 0;
            let mut weights: Vec<_> = (0..blocks)
                .map(|_| Weights([0; 16].map(|_: i32| noise() << 8)))
                .collect();
            let inputs: Vec<_> = (0..=blocks * 16)
                .map(|_| match (extreme, noise() & 1) {
                    (false, _) => noise() as i16,
                    (true, 0) => i16::MIN,
                    (true, _) => i16::MAX,
                })
                .collect();
            let factor = if extreme {
                32_767
            } else {
                noise() % 65_535 - 32_767
            };
            let shift = round as u32 % 17;
            let mut expected = weights.clone();
            let sum = Plain.adapt(&mut expected, &inputs, factor, shift);
            assert_eq!(run(Adapt(&mut weights, &inputs, factor, shift)), sum);
            assert!(weights.iter().zip(&expected).all(|(a, b)| a.0 == b.0));
        }
    }
}
