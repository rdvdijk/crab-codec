//! Random changes to input.

pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() >> 32) as usize % limit.max(1)
    }
}

const NUMBERS: [u32; 16] = [
    0,
    1,
    0x7F,
    0x80,
    0xFF,
    0x100,
    0x7FFF,
    0x8000,
    0xFFFF,
    0x1_0000,
    0x40_0000,
    0x7F_FFFF,
    0x80_0000,
    0x7FFF_FFFF,
    0x8000_0000,
    0xFFFF_FFFF,
];

const WORDS: [&[u8]; 16] = [
    b"\xCB\xA7\x5DF",
    b"\xCB\xA7\x5DE",
    b"BARC",
    b"CRAB",
    b"RIFF",
    b"RF64",
    b"WAVE",
    b"fmt ",
    b"data",
    b"ds64",
    b"LIST",
    b"INFOINAM",
    b"fLaC",
    b"ID3\x04\0\0\0\0\0\x05",
    b"\xFF\xF8",
    b"WAVEFORMATEXTENSIBLE_CHANNEL_MASK=0x",
];

/// Changes `input` in a few places. `other` is another input, from which parts are taken.
pub fn mutate(input: &mut Vec<u8>, other: &[u8], max_size: usize, random: &mut Random) {
    for _ in 0..1 << random.below(5) {
        let at = random.below(input.len() + 1);
        // The start decides the most, so it deserves more attention.
        let at = if random.below(3) == 0 {
            at.min(random.below(64))
        } else {
            at
        };
        let length = 1 << random.below(9);
        let end = (at + random.below(length) + 1).min(input.len());
        match random.below(10) {
            0 => {
                if let Some(byte) = input.get_mut(at) {
                    *byte ^= 1 << random.below(8);
                }
            }
            1 => {
                if let Some(byte) = input.get_mut(at) {
                    *byte = random.next() as u8;
                }
            }
            2 => {
                if let Some(byte) = input.get_mut(at) {
                    let change = random.below(33) as u8;
                    *byte = byte.wrapping_add(change).wrapping_sub(16);
                }
            }
            3 => {
                let number = NUMBERS[random.below(NUMBERS.len())];
                let bytes = match random.below(4) {
                    0 => number.to_be_bytes().to_vec(),
                    1 => (number as u16).to_le_bytes().to_vec(),
                    _ => number.to_le_bytes().to_vec(),
                };
                for (byte, new) in input[at..].iter_mut().zip(bytes) {
                    *byte = new;
                }
            }
            4 => drop(input.drain(at..end)),
            5 => {
                let copy = input[at..end].to_vec();
                let to = random.below(input.len() + 1);
                input.splice(to..to, copy);
            }
            6 => {
                let noise: Vec<_> = (at..end).map(|_| random.next() as u8).collect();
                input.splice(at..at, noise);
            }
            7 => {
                let word = WORDS[random.below(WORDS.len())].iter().copied();
                let end = if random.below(2) == 0 {
                    at
                } else {
                    (at + word.len()).min(input.len())
                };
                input.splice(at..end, word);
            }
            8 => {
                let from = random.below(other.len() + 1);
                let part = &other[from..(from + random.below(1_000)).min(other.len())];
                let end = if random.below(2) == 0 { at } else { end };
                input.splice(at..end, part.iter().copied());
            }
            _ => input[at..end].fill([0, 0xFF, random.next() as u8][random.below(3)]),
        }
        input.truncate(max_size);
    }
}
