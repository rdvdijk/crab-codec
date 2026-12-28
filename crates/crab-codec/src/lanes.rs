//! Groups of numbers that the compiler can keep in the processor's vector registers.
//!
//! Only additions, multiplications and the like are used, because IEEE 754 fixes their results.
//! Combined operations such as fused multiply-add round differently and would change the format.

use std::array::from_fn;
use std::ops::{Add, Mul, Sub};

/// Eight fit in one AVX register. The compiler handles larger groups badly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lanes<T, const N: usize>(pub [T; N]);

pub type F32s = Lanes<f32, 8>;
pub type F64s = Lanes<f64, 4>;

impl<T: Copy, const N: usize> Lanes<T, N> {
    #[inline(always)]
    pub fn all(value: T) -> Self {
        Self([value; N])
    }
}

impl<T: Copy + Add<Output = T>, const N: usize> Add for Lanes<T, N> {
    type Output = Self;

    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self(from_fn(|i| self.0[i] + other.0[i]))
    }
}

impl<T: Copy + Sub<Output = T>, const N: usize> Sub for Lanes<T, N> {
    type Output = Self;

    #[inline(always)]
    fn sub(self, other: Self) -> Self {
        Self(from_fn(|i| self.0[i] - other.0[i]))
    }
}

impl<T: Copy + Mul<Output = T>, const N: usize> Mul for Lanes<T, N> {
    type Output = Self;

    #[inline(always)]
    fn mul(self, other: Self) -> Self {
        Self(from_fn(|i| self.0[i] * other.0[i]))
    }
}
