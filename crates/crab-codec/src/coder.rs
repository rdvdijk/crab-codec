//! Range coder, and the trait that it shares with the coder in [`crate::ans`].
//!
//! Encoders and decoders implement the same trait, so that the models are written only once.
//! The encoder codes the value it is given. The decoder ignores that value and returns the one
//! it reads.

/// Probabilities are in units of 1/65536.
pub const PROBABILITY_BITS: u32 = 16;
pub const SYMBOL_BITS: u32 = 15;

const RENORMALIZE_BELOW: u64 = 1 << 32;

pub trait Coder {
    /// Whether the values come from the coder.
    const DECODES: bool;

    /// Chooses the state that codes the next values, if there is more than one.
    #[inline(always)]
    fn set_lane(&mut self, _: usize) {}

    /// Codes a bit that is 1 with probability `one`, which must not be 0.
    fn bit(&mut self, bit: bool, one: u16) -> bool;

    /// Codes the lowest `count` bits of `value`, at most 31, without modelling them.
    fn raw(&mut self, value: u32, count: u32) -> u32;

    /// Codes one of 16 symbols. `ends` has the probability of each symbol together with all
    /// symbols before it, in units of 1/32768. It has to increase from more than 0 to 32,768.
    fn symbol(&mut self, symbol: usize, ends: &[u16; 16]) -> usize;
}

pub struct RangeEncoder {
    low: u64,
    range: u64,
    out: Vec<u8>,
}

impl RangeEncoder {
    pub fn new(out: Vec<u8>) -> Self {
        Self {
            low: 0,
            range: u64::MAX,
            out,
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        // The decoder reads zeros past the end, so only the bytes that are needed to land inside
        // the final range are written.
        let mut value = 0;
        let mut length = 0;
        for bytes in 1..=8 {
            let mask = u64::MAX.checked_shr(8 * bytes).unwrap_or(0);
            let (rounded, carry) = self.low.overflowing_add(mask);
            let candidate = rounded & !mask;
            if candidate.wrapping_sub(self.low) < self.range {
                if carry {
                    self.propagate_carry();
                }
                value = candidate;
                length = bytes as usize;
                break;
            }
        }
        self.out.extend(&value.to_be_bytes()[..length]);
        self.out
    }

    fn advance(&mut self, offset: u64) {
        let (low, carry) = self.low.overflowing_add(offset);
        self.low = low;
        if carry {
            self.propagate_carry();
        }
    }

    fn propagate_carry(&mut self) {
        for byte in self.out.iter_mut().rev() {
            *byte = byte.wrapping_add(1);
            if *byte != 0 {
                break;
            }
        }
    }

    fn renormalize(&mut self) {
        if self.range < RENORMALIZE_BELOW {
            self.out.extend(((self.low >> 32) as u32).to_be_bytes());
            self.low <<= 32;
            self.range <<= 32;
        }
    }
}

impl Coder for RangeEncoder {
    const DECODES: bool = false;

    #[inline(always)]
    fn bit(&mut self, bit: bool, one: u16) -> bool {
        let bound = (self.range >> PROBABILITY_BITS) * u64::from(one);
        if bit {
            self.range = bound;
        } else {
            self.advance(bound);
            self.range -= bound;
        }
        self.renormalize();
        bit
    }

    #[inline(always)]
    fn raw(&mut self, value: u32, count: u32) -> u32 {
        let value = (u64::from(value) & ((1 << count) - 1)) as u32;
        self.range >>= count;
        self.advance(self.range * u64::from(value));
        self.renormalize();
        value
    }

    #[inline(always)]
    fn symbol(&mut self, symbol: usize, ends: &[u16; 16]) -> usize {
        let (start, end) = interval(symbol, ends);
        self.range >>= SYMBOL_BITS;
        self.advance(self.range * start);
        self.range *= end - start;
        self.renormalize();
        symbol
    }
}

/// Pairs 0 with -1, 1 with -2 and so on.
#[inline(always)]
pub fn to_number(value: i32) -> u32 {
    (value << 1 ^ value >> 31) as u32
}

#[inline(always)]
pub fn from_number(number: u32) -> i32 {
    ((number >> 1) ^ (number & 1).wrapping_neg()) as i32
}

/// Codes what is left of a number that is too large for the symbols.
#[inline(always)]
pub fn code_extra(coder: &mut impl Coder, extra: u32) -> u32 {
    let bits = coder.raw(32 - extra.leading_zeros(), 5);
    coder.raw(extra, bits)
}

/// Moves an average in units of 1/65536 towards the latest magnitude.
#[inline(always)]
pub fn follow(average: &mut u64, magnitude: u32, shift: u32) {
    let target = u64::from(magnitude) << 16;
    *average = *average - (*average >> shift) + (target >> shift);
}

/// Where a symbol starts and ends.
#[inline(always)]
pub fn interval(symbol: usize, ends: &[u16; 16]) -> (u64, u64) {
    let start = if symbol == 0 { 0 } else { ends[symbol - 1] };
    (start.into(), ends[symbol].into())
}

pub struct RangeDecoder<'a> {
    /// Position of the coded value inside the current range.
    offset: u64,
    range: u64,
    input: &'a [u8],
    /// How many bytes were read after the end of the input.
    missing: usize,
}

impl<'a> RangeDecoder<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        let mut decoder = Self {
            offset: 0,
            range: u64::MAX,
            input,
            missing: 0,
        };
        decoder.offset = u64::from(decoder.next_word()) << 32;
        decoder.offset |= u64::from(decoder.next_word());
        decoder
    }

    /// Whether more was read than an encoder can leave out. What follows is not in the input.
    pub fn is_exhausted(&self) -> bool {
        // The decoder is always 8 bytes ahead, and the encoder leaves out those it does not need.
        self.missing > 8
    }

    /// Returns `None` if the input was too short or too long.
    pub fn finish(self) -> Option<()> {
        (self.input.is_empty() && !self.is_exhausted()).then_some(())
    }

    fn next_word(&mut self) -> u32 {
        if let Some((word, rest)) = self.input.split_first_chunk() {
            self.input = rest;
            return u32::from_be_bytes(*word);
        }
        let mut word = [0; 4];
        word[..self.input.len()].copy_from_slice(self.input);
        self.missing = self.missing.saturating_add(word.len() - self.input.len());
        self.input = &[];
        u32::from_be_bytes(word)
    }

    #[inline(always)]
    fn renormalize(&mut self) {
        if self.range < RENORMALIZE_BELOW {
            self.offset = self.offset << 32 | u64::from(self.next_word());
            self.range <<= 32;
        }
    }
}

impl Coder for RangeDecoder<'_> {
    const DECODES: bool = true;

    #[inline(always)]
    fn bit(&mut self, _: bool, one: u16) -> bool {
        let bound = (self.range >> PROBABILITY_BITS) * u64::from(one);
        let bit = self.offset < bound;
        if bit {
            self.range = bound;
        } else {
            self.offset -= bound;
            self.range -= bound;
        }
        self.renormalize();
        bit
    }

    #[inline(always)]
    fn raw(&mut self, _: u32, count: u32) -> u32 {
        self.range >>= count;
        // Only damaged input can exceed the range.
        let value = (self.offset / self.range).min((1 << count) - 1);
        self.offset -= value * self.range;
        self.renormalize();
        value as u32
    }

    #[inline(always)]
    fn symbol(&mut self, _: usize, ends: &[u16; 16]) -> usize {
        self.range >>= SYMBOL_BITS;
        // Only damaged input can exceed the range.
        let value = (self.offset / self.range).min((1 << SYMBOL_BITS) - 1) as u16;
        let symbol: u16 = ends.iter().map(|&end| u16::from(end <= value)).sum();
        let symbol = usize::from(symbol);
        let (start, end) = interval(symbol, ends);
        self.offset -= self.range * start;
        self.range *= end - start;
        self.renormalize();
        symbol
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crab_test_signals::Noise;

    fn code(coder: &mut impl Coder, seed: u32) -> Vec<u32> {
        let mut noise = Noise::new(seed);
        let mut coded = Vec::new();
        for _ in 0..5_000 {
            let state = noise.next_u32();
            if state & 3 == 0 {
                coded.push(coder.raw(state >> 2, state >> 27));
            } else if state & 3 == 1 {
                let mut ends = std::array::from_fn(|i| i as u16 * (state >> 21 | 1) as u16 + 1);
                ends[15] = 1 << 15;
                coded.push(coder.symbol((state >> 2) as usize % 16, &ends) as u32);
            } else {
                let one = ((state >> 8) as u16).max(1);
                let bit = (state >> 16) as u16 <= one;
                coded.push(u32::from(coder.bit(bit, one)));
            }
        }
        coded
    }

    #[test]
    fn decoder_returns_what_was_encoded() {
        for seed in 0..200 {
            let mut encoder = RangeEncoder::new(vec![0xFF, 0xAB]);
            let expected = code(&mut encoder, seed);
            let bytes = encoder.finish();
            assert_eq!(bytes[..2], [0xFF, 0xAB], "a carry reached the header");
            assert_eq!(code(&mut RangeDecoder::new(&bytes[2..]), seed), expected);
        }
    }

    #[test]
    fn likely_bits_cost_almost_nothing() {
        let mut encoder = RangeEncoder::new(Vec::new());
        for _ in 0..10_000 {
            encoder.bit(true, u16::MAX);
        }
        assert!(encoder.finish().len() <= 1);
    }

    #[test]
    fn unlikely_bits_can_repeat() {
        let mut encoder = RangeEncoder::new(Vec::new());
        for i in 0..1_000 {
            encoder.bit(i % 2 == 0, if i % 2 == 0 { 1 } else { u16::MAX });
        }
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        for i in 0..1_000 {
            let one = if i % 2 == 0 { 1 } else { u16::MAX };
            assert_eq!(decoder.bit(false, one), i % 2 == 0);
        }
    }
}
