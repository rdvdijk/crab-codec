//! Generated audio that is likely to expose bugs in a lossless codec.
//!
//! Only integer arithmetic is used, so every platform gets the same samples.

pub mod files;

/// Interleaved PCM audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signal {
    /// What makes this one special, for messages.
    pub name: String,
    /// Samples per second of each channel.
    pub sample_rate: u32,
    /// Bits per sample.
    pub bits: u32,
    /// The number of channels.
    pub channels: usize,
    /// Interleaved samples.
    pub samples: Vec<i32>,
}

impl Signal {
    /// Number of samples per channel.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }
}

/// Long enough to span several blocks, and prime so that it never ends on a block boundary.
const FRAMES: usize = 10_007;

const BIT_DEPTHS: [u32; 5] = [8, 12, 16, 20, 24];

/// Returns every edge case.
pub fn all() -> Vec<Signal> {
    let mut signals = Vec::new();
    for bits in BIT_DEPTHS {
        signals.extend(extremes(bits));
        signals.extend(waveforms(bits));
        signals.extend(stereo_relations(bits));
    }
    signals.extend(lengths());
    signals.extend(channel_counts());
    signals.extend(sample_rates());
    signals.extend(unused_values());
    signals
}

fn extremes(bits: u32) -> Vec<Signal> {
    let (min, max) = range(bits);
    let mut noise = Noise::new(bits);
    let mut signs = Noise::new(bits + 100);
    vec![
        mono("silence", bits, |_| 0),
        mono("constant-min", bits, |_| min),
        mono("constant-max", bits, |_| max),
        mono("alternating-extremes", bits, |i| {
            if i % 2 == 0 { min } else { max }
        }),
        mono("random-extremes", bits, |_| {
            if signs.next_u32() & 1 == 0 { min } else { max }
        }),
        mono("full-scale-noise", bits, |_| noise.sample(bits)),
    ]
}

fn waveforms(bits: u32) -> Vec<Signal> {
    let (min, max) = range(bits);
    let mut quiet = Noise::new(bits + 200);
    let mut burst = Noise::new(bits + 300);
    vec![
        mono("impulse", bits, |i| if i == FRAMES / 2 { max } else { 0 }),
        mono("step", bits, |i| if i < FRAMES / 2 { min } else { max }),
        mono("ramp", bits, |i| {
            let span = i64::from(max) - i64::from(min);
            (i64::from(min) + span * i as i64 / (FRAMES as i64 - 1)) as i32
        }),
        mono("one-bit-noise", bits, |_| (quiet.next_u32() & 1) as i32),
        mono("silence-then-noise", bits, |i| {
            if i < FRAMES / 2 {
                0
            } else {
                burst.sample(bits)
            }
        }),
        Signal {
            name: format!("sine-{bits}bit"),
            sample_rate: 44_100,
            bits,
            channels: 1,
            samples: sine(FRAMES, max),
        },
    ]
}

fn stereo_relations(bits: u32) -> Vec<Signal> {
    let (min, max) = range(bits);
    let mut identical = Noise::new(bits + 400);
    let mut inverted = Noise::new(bits + 500);
    let mut left_only = Noise::new(bits + 600);
    let mut independent = Noise::new(bits + 700);
    vec![
        // The difference between the channels needs one bit more than a sample has.
        stereo("opposite-extremes", bits, |i| {
            if i % 2 == 0 { [min, max] } else { [max, min] }
        }),
        stereo("identical", bits, |_| [identical.sample(bits); 2]),
        stereo("inverted", bits, |_| {
            let sample = inverted.sample(bits).max(-max);
            [sample, -sample]
        }),
        stereo("silent-right", bits, |_| [left_only.sample(bits), 0]),
        stereo("independent", bits, |_| {
            [independent.sample(bits), independent.sample(bits)]
        }),
    ]
}

fn lengths() -> Vec<Signal> {
    [
        0, 1, 2, 3, 15, 16, 17, 31, 32, 33, 255, 256, 257, 4_095, 4_096, 4_097, 65_535, 65_536,
        65_537,
    ]
    .into_iter()
    .map(|frames| {
        let mut noise = Noise::new(frames as u32 + 1_000);
        build(
            &format!("length-{frames}"),
            44_100,
            16,
            2,
            frames,
            |_, _| noise.sample(12),
        )
    })
    .collect()
}

fn channel_counts() -> Vec<Signal> {
    (1..=8)
        .map(|channels| {
            let mut noise = Noise::new(channels as u32 + 2_000);
            build(
                &format!("channels-{channels}"),
                48_000,
                24,
                channels,
                FRAMES,
                |_, channel| noise.sample(24) >> (2 * channel),
            )
        })
        .collect()
}

fn sample_rates() -> Vec<Signal> {
    [1, 8_000, 44_100, 48_000, 96_000, 192_000, 384_000, 768_000]
        .into_iter()
        .map(|rate| {
            let mut noise = Noise::new(rate);
            build(&format!("rate-{rate}"), rate, 16, 1, 1_000, |_, _| {
                noise.sample(10)
            })
        })
        .collect()
}

fn unused_values() -> Vec<Signal> {
    let mut padded = Noise::new(3_000);
    let mut one_channel = Noise::new(3_001);
    let mut sometimes = Noise::new(3_002);
    let mut sparse = Noise::new(3_003);
    vec![
        stereo("16bit-stored-as-24bit", 24, |_| {
            [padded.sample(16) << 8, padded.sample(16) << 8]
        }),
        stereo("only-left-padded", 24, |_| {
            [one_channel.sample(16) << 8, one_channel.sample(24)]
        }),
        mono("padding-ends-halfway", 24, |i| {
            if i < FRAMES / 2 {
                sometimes.sample(16) << 8
            } else {
                sometimes.sample(24)
            }
        }),
        // Digital gain leaves gaps between the values that occur, without unused low bits.
        mono("multiples-of-three", 16, |_| sparse.sample(14) * 3),
    ]
}

fn range(bits: u32) -> (i32, i32) {
    (-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
}

fn mono(name: &str, bits: u32, mut sample: impl FnMut(usize) -> i32) -> Signal {
    let name = format!("{name}-{bits}bit");
    build(&name, 44_100, bits, 1, FRAMES, |i, _| sample(i))
}

fn stereo(name: &str, bits: u32, mut frame: impl FnMut(usize) -> [i32; 2]) -> Signal {
    let mut current = [0; 2];
    let name = format!("stereo-{name}-{bits}bit");
    build(&name, 44_100, bits, 2, FRAMES, |i, channel| {
        if channel == 0 {
            current = frame(i);
        }
        current[channel]
    })
}

fn build(
    name: &str,
    sample_rate: u32,
    bits: u32,
    channels: usize,
    frames: usize,
    mut sample: impl FnMut(usize, usize) -> i32,
) -> Signal {
    let mut samples = Vec::with_capacity(frames * channels);
    for frame in 0..frames {
        for channel in 0..channels {
            samples.push(sample(frame, channel));
        }
    }
    Signal {
        name: name.to_owned(),
        sample_rate,
        bits,
        channels,
        samples,
    }
}

/// A sine wave of about 440 Hz at 44.1 kHz, from the recurrence `y[n] = 2cos(w)y[n-1] - y[n-2]`.
///
/// `f64::sin` may round differently between platforms, which would change the samples.
fn sine(frames: usize, peak: i32) -> Vec<i32> {
    const SHIFT: u32 = 30;
    const TWO_COS_W: i128 = 2_143_265_269;
    const SIN_W: i128 = 67_268_126;

    let unit = 1_i128 << 60;
    let mut previous = 0;
    let mut current = (SIN_W * unit) >> SHIFT;
    let mut samples = Vec::with_capacity(frames);
    for _ in 0..frames {
        let scaled = (previous * i128::from(peak)) >> 60;
        samples.push(scaled.clamp(-i128::from(peak), i128::from(peak)) as i32);
        let next = ((TWO_COS_W * current) >> SHIFT) - previous;
        previous = current;
        current = next;
    }
    samples
}

/// Xorshift generator: small, and identical on every platform.
#[derive(Debug)]
pub struct Noise(u32);

impl Noise {
    /// Equal seeds give equal noise.
    pub fn new(seed: u32) -> Self {
        // Xorshift stays at zero forever if it starts there.
        Self(seed.wrapping_mul(0x9E37_79B9) | 1)
    }

    /// 32 random bits.
    pub fn next_u32(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// A uniformly distributed sample that uses the full range of `bits`.
    pub fn sample(&mut self, bits: u32) -> i32 {
        self.next_u32() as i32 >> (32 - bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn find(name: &str) -> Signal {
        all().into_iter().find(|s| s.name == name).unwrap()
    }

    #[test]
    fn samples_fit_their_bit_depth() {
        for signal in all() {
            let (min, max) = range(signal.bits);
            assert_eq!(signal.samples.len() % signal.channels, 0, "{}", signal.name);
            assert!(
                signal.samples.iter().all(|s| (min..=max).contains(s)),
                "{}",
                signal.name
            );
        }
    }

    #[test]
    fn names_are_unique() {
        let signals = all();
        let names: HashSet<_> = signals.iter().map(|s| &s.name).collect();
        assert_eq!(names.len(), signals.len());
    }

    #[test]
    fn full_scale_noise_reaches_nearly_the_whole_range() {
        for bits in BIT_DEPTHS {
            let noise = find(&format!("full-scale-noise-{bits}bit"));
            let (min, max) = range(bits);
            assert!(*noise.samples.iter().min().unwrap() < min / 100 * 99);
            assert!(*noise.samples.iter().max().unwrap() > max / 100 * 99);
        }
    }

    #[test]
    fn sine_keeps_its_amplitude_and_pitch() {
        let sine = find("sine-16bit").samples;
        let (first, last) = (&sine[..1_000], &sine[sine.len() - 1_000..]);
        for part in [first, last] {
            assert!(*part.iter().max().unwrap() > 32_700);
            assert!(*part.iter().min().unwrap() < -32_700);
        }
        let rising = sine.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((98..=101).contains(&rising), "{rising} periods");
    }

    /// Changing a signal would silently invalidate results that were recorded with it.
    #[test]
    fn samples_never_change() {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for sample in all().iter().flat_map(|s| &s.samples) {
            for byte in sample.to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(hash, 0xbdd2_9b7d_f193_5017);
    }
}
