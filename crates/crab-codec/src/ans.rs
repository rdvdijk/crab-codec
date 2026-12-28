//! Entropy coder that decodes without divisions: asymmetric numeral systems, as in Zstandard.
//!
//! The last value that is encoded is the first one that is decoded. The encoder therefore collects
//! all values of a run and codes them backwards at the end.
//!
//! Each of the two channels of a pair has its own state, a lane. This lets the processor work on
//! the samples of both at the same time.

use crate::coder::{Coder, PROBABILITY_BITS, SYMBOL_BITS, interval};
use std::hint::select_unpredictable;

/// The state before the first value is encoded. States always have at least this value in between.
const START: u64 = 1 << 32;

#[derive(Clone, Copy)]
struct Step {
    lane: usize,
    /// The number of bits that the probabilities have, or that a raw value has.
    bits: u32,
    /// The raw value, or where the symbol starts.
    value: u32,
    /// The probability of the symbol. A raw value has 1.
    size: u32,
}

/// A step in 4 bytes, because an encoder has to remember many thousands of them:
///
/// - Bit 31 is the lane, and bit 30 is 1 for a symbol.
/// - A symbol has where it starts in bits 15 to 29, and its probability minus 1 below that.
/// - A raw value has its number of bits in bits 25 to 29, and is itself below that.
/// - All others have 0 as the number of bits, and their position in a separate list below that.
#[derive(Clone, Copy)]
struct PackedStep(u32);

const LANE_AT: u32 = 31;
const SYMBOL: u32 = 1 << 30;
const COUNT_AT: u32 = 25;

impl PackedStep {
    fn unpack(self, others: &[Step]) -> Step {
        let lane = (self.0 >> LANE_AT) as usize;
        if self.0 & SYMBOL != 0 {
            return Step {
                lane,
                bits: SYMBOL_BITS,
                value: self.0 >> SYMBOL_BITS & 0x7FFF,
                size: (self.0 & 0x7FFF) + 1,
            };
        }
        let value = self.0 & ((1 << COUNT_AT) - 1);
        match self.0 >> COUNT_AT & 31 {
            0 => others[value as usize],
            bits => Step {
                lane,
                bits,
                value,
                size: 1,
            },
        }
    }
}

pub struct AnsEncoder {
    steps: Vec<PackedStep>,
    others: Vec<Step>,
    lane: usize,
}

impl AnsEncoder {
    /// Has room for `steps` steps. More are possible, but need more memory for a moment.
    pub fn new(steps: usize) -> Self {
        Self {
            steps: Vec::with_capacity(steps),
            others: Vec::new(),
            lane: 0,
        }
    }

    /// Adds everything since the last call to `out`.
    pub fn finish_run(&mut self, lanes: usize, out: &mut Vec<u8>) {
        let start = out.len();
        let mut states = [START; 2];
        for step in self.steps.iter().rev() {
            let step = step.unpack(&self.others);
            let state = &mut states[step.lane];
            let size = u64::from(step.size);
            // The next state would not fit in 64 bits.
            if *state >> (64 - step.bits) >= size {
                out.extend((*state as u32).to_be_bytes());
                *state >>= 32;
            }
            *state = ((*state / size) << step.bits) + *state % size + u64::from(step.value);
        }
        for state in states[..lanes].iter().rev() {
            out.extend((*state as u32).to_be_bytes());
            out.extend(((*state >> 32) as u32).to_be_bytes());
        }
        // The decoder starts with the last word. This also turns the bytes of each word around.
        out[start..].reverse();
        self.steps.clear();
        self.others.clear();
    }

    #[inline(always)]
    fn push(&mut self, step: u32) {
        self.steps
            .push(PackedStep((self.lane as u32) << LANE_AT | step));
    }

    #[cold]
    fn push_other(&mut self, bits: u32, value: u32, size: u32) {
        self.push(self.others.len() as u32);
        self.others.push(Step {
            lane: self.lane,
            bits,
            value,
            size,
        });
    }
}

impl Coder for AnsEncoder {
    const DECODES: bool = false;

    #[inline(always)]
    fn set_lane(&mut self, lane: usize) {
        self.lane = lane;
    }

    #[inline(always)]
    fn bit(&mut self, bit: bool, one: u16) -> bool {
        let one = u32::from(one);
        let (start, size) = if bit {
            (0, one)
        } else {
            (one, (1 << PROBABILITY_BITS) - one)
        };
        self.push_other(PROBABILITY_BITS, start, size);
        bit
    }

    #[inline(always)]
    fn raw(&mut self, value: u32, count: u32) -> u32 {
        let value = (u64::from(value) & ((1 << count) - 1)) as u32;
        match count {
            0 => {}
            1..=COUNT_AT => self.push(count << COUNT_AT | value),
            _ => self.push_other(count, value, 1),
        }
        value
    }

    #[inline(always)]
    fn symbol(&mut self, symbol: usize, ends: &[u16; 16]) -> usize {
        let (start, end) = interval(symbol, ends);
        self.push(SYMBOL | (start as u32) << SYMBOL_BITS | (end - start - 1) as u32);
        symbol
    }
}

pub struct AnsDecoder<'a> {
    states: [u64; 2],
    lane: usize,
    input: &'a [u8],
    too_short: bool,
}

impl<'a> AnsDecoder<'a> {
    pub fn new(input: &'a [u8], lanes: usize) -> Self {
        let mut decoder = Self {
            states: [START; 2],
            lane: 0,
            input,
            too_short: false,
        };
        for lane in 0..lanes {
            let high = u64::from(decoder.next_word());
            decoder.states[lane] = high << 32 | u64::from(decoder.next_word());
        }
        decoder
    }

    /// The input after this run, or `None` if the run was damaged.
    pub fn finish_run(self) -> Option<&'a [u8]> {
        (self.states == [START; 2] && !self.too_short).then_some(self.input)
    }

    fn next_word(&mut self) -> u32 {
        if let Some((word, rest)) = self.input.split_first_chunk() {
            self.input = rest;
            return u32::from_le_bytes(*word);
        }
        self.too_short = true;
        0
    }

    #[inline(always)]
    fn set_state(&mut self, state: u64) {
        // The processor cannot predict this, so there is no branch for it.
        let refill = state < START;
        let word = self
            .input
            .first_chunk()
            .map(|word| u32::from_le_bytes(*word));
        self.too_short |= refill && word.is_none();
        let refilled = state << 32 | u64::from(word.unwrap_or(0));
        self.states[self.lane] = select_unpredictable(refill, refilled, state);
        let used = select_unpredictable(refill, 4, 0);
        self.input = self.input.get(used..).unwrap_or(&[]);
    }
}

impl Coder for AnsDecoder<'_> {
    const DECODES: bool = true;

    #[inline(always)]
    fn set_lane(&mut self, lane: usize) {
        self.lane = lane;
    }

    #[inline(always)]
    fn bit(&mut self, _: bool, one: u16) -> bool {
        let (state, one) = (self.states[self.lane], u64::from(one));
        let value = state & ((1 << PROBABILITY_BITS) - 1);
        let rest = state >> PROBABILITY_BITS;
        let bit = value < one;
        self.set_state(if bit {
            rest * one + value
        } else {
            rest * ((1 << PROBABILITY_BITS) - one) + value - one
        });
        bit
    }

    #[inline(always)]
    fn raw(&mut self, _: u32, count: u32) -> u32 {
        let state = self.states[self.lane];
        self.set_state(state >> count);
        (state & ((1 << count) - 1)) as u32
    }

    #[inline(always)]
    fn symbol(&mut self, _: usize, ends: &[u16; 16]) -> usize {
        let state = self.states[self.lane];
        let value = (state & ((1 << SYMBOL_BITS) - 1)) as u16;
        let symbol: u16 = ends.iter().map(|&end| u16::from(end <= value)).sum();
        // The last end is above every value, but the compiler does not know that.
        let symbol = usize::from(symbol).min(15);
        let (start, end) = interval(symbol, ends);
        self.set_state((state >> SYMBOL_BITS) * (end - start) + u64::from(value) - start);
        symbol
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(coder: &mut impl Coder, seed: u32, lanes: usize) -> Vec<u32> {
        let mut state = seed | 1;
        let mut coded = Vec::new();
        let ends: [u16; 16] = std::array::from_fn(|i| if i < 15 { i as u16 + 1 } else { 1 << 15 });
        for i in 0..5_000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let value = state >> 7;
            coder.set_lane(i % lanes);
            coded.push(match value % 4 {
                0 => u32::from(coder.bit(value & 64 > 0, 1)),
                1 => u32::from(coder.bit(value & 64 > 0, u16::MAX)),
                2 => coder.raw(value, value >> 3 & 31),
                _ => coder.symbol((value >> 3 & 15) as usize, &ends) as u32,
            });
        }
        coded
    }

    /// The decoder has to make the same choices as the encoder, without knowing the values.
    struct Blind<'a>(AnsDecoder<'a>);

    impl Coder for Blind<'_> {
        const DECODES: bool = true;

        fn set_lane(&mut self, lane: usize) {
            self.0.set_lane(lane);
        }

        fn bit(&mut self, _: bool, one: u16) -> bool {
            self.0.bit(false, one)
        }

        fn raw(&mut self, _: u32, count: u32) -> u32 {
            self.0.raw(0, count)
        }

        fn symbol(&mut self, _: usize, ends: &[u16; 16]) -> usize {
            self.0.symbol(0, ends)
        }
    }

    #[test]
    fn runs_come_back() {
        let mut encoder = AnsEncoder::new(0);
        let mut bytes = Vec::new();
        let mut expected = Vec::new();
        for seed in 0..50 {
            let lanes = 1 + seed as usize % 2;
            expected.push(code(&mut encoder, seed, lanes));
            encoder.finish_run(lanes, &mut bytes);
        }
        let mut input = &bytes[..];
        for (seed, expected) in expected.iter().enumerate() {
            let lanes = 1 + seed % 2;
            let mut decoder = Blind(AnsDecoder::new(input, lanes));
            assert_eq!(code(&mut decoder, seed as u32, lanes), *expected);
            input = decoder.0.finish_run().unwrap();
        }
        assert!(input.is_empty());
    }

    #[test]
    fn missing_input_is_noticed() {
        let mut encoder = AnsEncoder::new(0);
        let mut bytes = Vec::new();
        code(&mut encoder, 1, 2);
        encoder.finish_run(2, &mut bytes);
        for length in [0, 3, 8, 16, bytes.len() - 4, bytes.len() - 1] {
            let mut decoder = Blind(AnsDecoder::new(&bytes[..length], 2));
            code(&mut decoder, 1, 2);
            assert!(decoder.0.finish_run().is_none());
        }
    }
}
