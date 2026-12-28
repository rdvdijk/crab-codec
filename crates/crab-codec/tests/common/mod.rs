#![allow(dead_code)] // Each test program uses only some of these.

use crab_codec::{AudioFormat, Decoder, Encoder, EncoderOptions, Error};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, thread};

/// The folder with everything that the tests need, if they do not run where they were built. See
/// `tools/windows/test.sh`.
pub fn moved_to() -> Option<PathBuf> {
    env::var_os("CRAB_TEST_FOLDER").map(PathBuf::from)
}

pub fn testdata() -> PathBuf {
    moved_to().map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata"),
        |folder| folder.join("testdata"),
    )
}

pub fn read_flac(path: &Path) -> (AudioFormat, Vec<i32>) {
    let mut flac = claxon::FlacReader::open(path).unwrap();
    let info = flac.streaminfo();
    let format = AudioFormat::new(
        info.sample_rate,
        info.channels as u8,
        info.bits_per_sample as u8,
    );
    (format, flac.samples().map(Result::unwrap).collect())
}

pub fn encode(format: AudioFormat, options: EncoderOptions, samples: &[i32]) -> Vec<u8> {
    let mut encoder = Encoder::with_options(Vec::new(), format, options).unwrap();
    encoder.write(samples).unwrap();
    encoder.finish().unwrap()
}

/// Everything that can be decoded, with the position of each piece, and the problems on the way.
pub struct Decoded {
    pub blocks: Vec<(u64, Vec<i32>)>,
    pub errors: Vec<Error>,
}

impl Decoded {
    pub fn read(decoder: &mut Decoder<impl Read>) -> Self {
        let mut blocks = Vec::new();
        let mut errors = Vec::new();
        loop {
            match decoder.read() {
                Ok(Some(block)) => blocks.push((block.position, block.samples)),
                Ok(None) => return Self { blocks, errors },
                Err(error) => errors.push(error),
            }
        }
    }

    pub fn samples(self) -> Vec<i32> {
        assert!(self.errors.is_empty(), "{:?}", self.errors);
        self.blocks.into_iter().flat_map(|(_, s)| s).collect()
    }
}

pub fn decode(file: &[u8]) -> Vec<i32> {
    Decoded::read(&mut Decoder::new(file).unwrap()).samples()
}

pub fn for_each<T: Sync>(items: &[T], test: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism().map_or(1, |count| count.get());
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    test(item);
                }
            });
        }
    });
}

pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 32) as usize) % limit
    }

    pub fn pick<T: Copy>(&mut self, options: &[T]) -> T {
        options[self.below(options.len())]
    }

    /// Audio that changes its character every so often, to reach as many code paths as possible.
    pub fn audio(&mut self, bits: u32, channels: usize, frames: usize) -> Vec<i32> {
        let limit = 1_i64 << (bits - 1);
        let mut samples = Vec::with_capacity(frames * channels);
        let mut state = vec![0_i64; channels];
        while samples.len() < frames * channels {
            let kind = self.below(6);
            let size = 1_i64 << self.below(bits as usize);
            let step = 1 + self.below(5) as i64;
            for _ in 0..1 + self.below(3_000) {
                let shared = self.below(2 * size as usize) as i64 - size;
                for value in &mut state {
                    let own = self.below(2 * size as usize) as i64 - size;
                    *value = match kind {
                        0 => 0,
                        1 => own,
                        2 => *value + own / 8,
                        3 => shared + own / 16,
                        4 => own * step / step * step,
                        _ => {
                            if own > 0 {
                                limit - 1
                            } else {
                                -limit
                            }
                        }
                    };
                    *value = (*value).clamp(-limit, limit - 1);
                    samples.push(*value as i32);
                }
            }
        }
        samples.truncate(frames * channels);
        samples
    }
}
