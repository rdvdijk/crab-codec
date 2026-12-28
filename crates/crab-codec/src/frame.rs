//! Frames: stretches of audio that can be decoded without any other data.

use crate::coder::{Coder, RangeDecoder, RangeEncoder};
use crate::least_squares::{PADDING, PREDICTION_BITS};
use crate::predictor::{ChooseScale, Predictor};
use crate::residual::ResidualModel;
use crate::settings::{Filter, Settings};
use crate::simd::{self, Kernels, Task};
use crate::sparse::UsedValues;
use std::ops::RangeInclusive;

const VERBATIM: u8 = 0;
const COMPRESSED: u8 = 1;
/// All samples of each channel have the same value.
const CONSTANT: u8 = 2;
const CONSTANT_BYTES: usize = 3;

/// Flag in a channel's scale byte: the channel is renumbered with [`UsedValues`].
const SPARSE: u8 = 0x80;

/// Encodes channels of equal length whose samples fit in `bits`, at most 24.
///
/// Each channel starts with [`PADDING`] zeros, which are not encoded. The channels are only
/// mutable because this works in place, and get their samples back.
pub fn encode_frame(channels: &mut [Vec<i32>], bits: u32, settings: &Settings) -> Vec<u8> {
    assert!((1..=24).contains(&bits), "unsupported bit depth");
    assert!(settings.is_valid(), "unsupported settings");
    assert!(
        channels
            .windows(2)
            .all(|pair| pair[0].len() == pair[1].len()),
        "channels differ in length"
    );

    let samples = || channels.iter().map(|channel| &channel[PADDING..]);
    if samples().all(|c| c.windows(2).all(|w| w[0] == w[1])) {
        let mut out = vec![CONSTANT];
        for channel in samples() {
            let value = channel.first().copied().unwrap_or(0);
            out.extend(&value.to_le_bytes()[..CONSTANT_BYTES]);
        }
        return out;
    }
    let bytes = bits.div_ceil(8) as usize;
    let verbatim_bytes = samples().map(<[_]>::len).sum::<usize>() * bytes;
    let compressed = encode_compressed(channels, bits, settings);
    if compressed.len() <= verbatim_bytes {
        return compressed;
    }
    let mut out = Vec::with_capacity(1 + verbatim_bytes);
    out.push(VERBATIM);
    for sample in channels.iter().flat_map(|channel| &channel[PADDING..]) {
        out.extend(&sample.to_le_bytes()[..bytes]);
    }
    out
}

fn encode_compressed(channels: &mut [Vec<i32>], bits: u32, settings: &Settings) -> Vec<u8> {
    let used = channels.iter().flatten().fold(0, |used, s| used | s);
    let unused_bits = used.trailing_zeros();
    let limit = 1 << (bits - unused_bits - 1);

    let mut header = vec![COMPRESSED, unused_bits as u8, settings.filters.len() as u8];
    for filter in &settings.filters {
        header.extend(filter.taps.to_le_bytes());
        header.extend(filter.rate.to_le_bytes());
    }

    change_samples(channels, |_, sample| sample >> unused_bits);
    let none = vec![None; channels.len()];
    let mut best = encode_samples(header.clone(), channels, &none, settings, limit);
    let used_values: Vec<_> = channels
        .iter()
        .map(|channel| UsedValues::find(&channel[PADDING..]))
        .collect();
    if used_values.iter().any(Option::is_some) {
        change_samples(channels, |channel, sample| {
            let used = used_values[channel].as_ref();
            used.map_or(sample, |used| used.number(sample))
        });
        let sparse = encode_samples(header, channels, &used_values, settings, limit);
        if sparse.len() < best.len() {
            best = sparse;
        }
        change_samples(channels, |channel, sample| {
            let used = used_values[channel].as_ref();
            used.map_or(sample, |used| used.value(sample))
        });
    }
    change_samples(channels, |_, sample| sample << unused_bits);
    best
}

/// Replaces every sample by the result of a function of its channel and value.
fn change_samples(channels: &mut [Vec<i32>], change: impl Fn(usize, i32) -> i32) {
    for (i, channel) in channels.iter_mut().enumerate() {
        for sample in &mut channel[PADDING..] {
            *sample = change(i, *sample);
        }
    }
}

fn encode_samples(
    mut out: Vec<u8>,
    channels: &mut [Vec<i32>],
    used_values: &[Option<UsedValues>],
    settings: &Settings,
    limit: i64,
) -> Vec<u8> {
    let scale = |own, other, other_is_ahead| {
        simd::run(ChooseScale {
            own,
            other,
            other_is_ahead,
            limit,
        }) as u8
    };
    let mut scales = Vec::with_capacity(channels.len());
    for pair in channels.chunks(2) {
        match pair {
            [left, right] => {
                scales.push(scale(left, Some(&right[..]), false));
                scales.push(scale(right, Some(&left[..]), true));
            }
            [single] => scales.push(scale(single, None, false)),
            _ => unreachable!(),
        }
    }
    let flags = scales.iter().zip(used_values);
    out.extend(flags.map(|(scale, used)| scale | if used.is_some() { SPARSE } else { 0 }));

    let mut coder = RangeEncoder::new(out);
    for used in used_values.iter().flatten() {
        UsedValues::code(&mut coder, Some(used), limit, channels[0].len() - PADDING);
    }
    for (pair, scales) in channels.chunks_mut(2).zip(scales.chunks(2)) {
        simd::run(CodePair {
            coder: &mut coder,
            channels: pair,
            settings,
            scales,
            limit,
        });
    }
    coder.finish()
}

/// The most bytes that [`encode_frame`] can produce.
pub fn max_frame_bytes(channels: usize, samples: usize, bits: u32) -> usize {
    let verbatim = samples * bits.div_ceil(8) as usize;
    1 + channels * verbatim.max(CONSTANT_BYTES)
}

/// Decodes a frame with the given number of samples per channel and bits per sample.
///
/// Replaces the contents of the channels by [`PADDING`] zeros and the samples. Returns `None` if
/// the data is invalid.
pub fn decode_frame(
    data: &[u8],
    channels: &mut [Vec<i32>],
    samples: usize,
    bits: u32,
) -> Option<()> {
    let mut input = Input(data);
    let range = sample_range(bits);
    for channel in &mut *channels {
        channel.clear();
        channel.resize(PADDING, 0);
    }
    match input.byte()? {
        CONSTANT => {
            let (values, _) = input
                .take(channels.len() * CONSTANT_BYTES)?
                .as_chunks::<CONSTANT_BYTES>();
            for (channel, bytes) in channels.iter_mut().zip(values) {
                let value = read_sample(bytes);
                // Checked first, because the samples can take much more memory than the payload.
                if !range.contains(&value) {
                    return None;
                }
                channel.resize(PADDING + samples, value);
            }
            Some(())
        }
        VERBATIM => {
            let bytes = bits.div_ceil(8) as usize;
            for channel in &mut *channels {
                let data = input.take(samples.checked_mul(bytes)?)?;
                channel.extend(data.chunks_exact(bytes).map(read_sample));
            }
            let valid = channels.iter().flatten().all(|s| range.contains(s));
            valid.then_some(())
        }
        COMPRESSED => decode_compressed(input, channels, samples, bits),
        _ => None,
    }
}

pub fn sample_range(bits: u32) -> RangeInclusive<i32> {
    let limit = 1 << (bits - 1);
    -limit..=limit - 1
}

fn decode_compressed(
    mut input: Input,
    channels: &mut [Vec<i32>],
    samples: usize,
    bits: u32,
) -> Option<()> {
    let unused_bits = u32::from(input.byte()?);
    if unused_bits >= bits {
        return None;
    }
    let limit = 1 << (bits - unused_bits - 1);
    let count = usize::from(input.byte()?);
    let mut settings = Settings {
        filters: Vec::new(),
    };
    for _ in 0..count.min(Settings::MAX_FILTERS + 1) {
        settings.filters.push(Filter {
            taps: input.u16()?,
            rate: input.u16()?,
        });
    }
    let flags = input.take(channels.len())?;
    let scales: Vec<_> = flags.iter().map(|flags| flags & !SPARSE).collect();
    if !settings.is_valid() || scales.iter().any(|&scale| scale > 32) {
        return None;
    }

    let mut coder = RangeDecoder::new(input.0);
    let mut used_values = Vec::with_capacity(channels.len());
    for flags in flags {
        used_values.push(if flags & SPARSE == 0 {
            None
        } else {
            Some(UsedValues::code(&mut coder, None, limit, samples)?)
        });
    }
    for channel in &mut *channels {
        channel.resize(PADDING + samples, 0);
    }
    for (pair, scales) in channels.chunks_mut(2).zip(scales.chunks(2)) {
        simd::run(CodePair {
            coder: &mut coder,
            channels: pair,
            settings: &settings,
            scales,
            limit,
        });
    }
    change_samples(channels, |channel, sample| {
        let used = used_values[channel].as_ref();
        used.map_or(sample, |used| used.value(sample)) << unused_bits
    });
    Some(())
}

/// Codes one channel, or two that are predicted from each other.
///
/// The encoder leaves the samples as they are and the decoder fills them in.
struct CodePair<'a, C> {
    coder: &'a mut C,
    channels: &'a mut [Vec<i32>],
    settings: &'a Settings,
    scales: &'a [u8],
    limit: i64,
}

impl<C: Coder> Task for CodePair<'_, C> {
    type Output = ();

    #[inline(always)]
    fn run<K: Kernels>(self, kernels: K) {
        let Self {
            coder,
            channels,
            limit,
            ..
        } = self;
        let mut states: Vec<_> = self
            .scales
            .iter()
            .enumerate()
            .map(|(i, &scale)| {
                let predictor = Predictor::new(self.settings, i == 1, scale.into());
                (predictor, ResidualModel::new())
            })
            .collect();
        for at in PADDING..channels[0].len() {
            for (i, (predictor, residuals)) in states.iter_mut().enumerate() {
                let [first, rest @ ..] = &mut *channels else {
                    return;
                };
                let (own, other) = match rest.first_mut() {
                    None => (first, None),
                    Some(second) if i == 0 => (first, Some(&*second)),
                    Some(second) => (second, Some(&*first)),
                };
                let other = other.map(Vec::as_slice);
                let prediction = predictor.predict(own, other, at, limit);
                let rounded = (prediction + (1 << (PREDICTION_BITS - 1))) >> PREDICTION_BITS;
                let prediction = rounded.clamp(-limit, limit - 1) as i32;
                let residual = residuals.code(coder, own[at].wrapping_sub(prediction));
                // Damaged input can give impossible samples, which must not overflow later sums.
                let sample = i64::from(prediction.wrapping_add(residual));
                own[at] = sample.clamp(-limit, limit - 1) as i32;
                predictor.update(kernels, own, other, at);
            }
        }
    }
}

fn read_sample(bytes: &[u8]) -> i32 {
    let mut word = [0; 4];
    word[4 - bytes.len()..].copy_from_slice(bytes);
    i32::from_le_bytes(word) >> (32 - 8 * bytes.len())
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(channels: &[&[i32]], bits: u32, settings: &Settings) -> Vec<u8> {
        let padded = channels.iter().map(|c| [&[0; PADDING], *c].concat());
        let mut padded: Vec<_> = padded.collect();
        let before = padded.clone();
        let frame = encode_frame(&mut padded, bits, settings);
        assert!(padded == before);
        frame
    }

    fn decode(data: &[u8], channels: usize, samples: usize, bits: u32) -> Option<Vec<Vec<i32>>> {
        // What was in the buffers before must not matter.
        let mut decoded = vec![vec![7; 100]; channels];
        decode_frame(data, &mut decoded, samples, bits)?;
        Some(decoded.iter().map(|c| c[PADDING..].to_vec()).collect())
    }

    #[test]
    fn every_kind_of_frame_leaves_the_input_unchanged() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as i32 >> 16
        };
        let loud: Vec<_> = (0..500).map(|_| noise()).collect();
        let shifted: Vec<_> = loud.iter().map(|sample| sample >> 8 << 4).collect();
        let sparse: Vec<_> = loud.iter().map(|sample| (sample >> 10) * 3).collect();
        let frames = [
            (vec![5; 500], CONSTANT),
            (loud, VERBATIM),
            (shifted, COMPRESSED),
            (sparse, COMPRESSED),
        ];
        for (samples, kind) in frames {
            let frame = encode(&[&samples], 16, &Settings::fast());
            assert_eq!(frame[0], kind);
            assert!(decode(&frame, 1, 500, 16).unwrap() == [samples]);
        }
    }

    /// Damaged frames usually fail their checksum, but the decoder must not depend on that.
    #[test]
    fn damaged_frames_never_panic() {
        let mut state = 1_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as i32 >> 19
        };
        let dense: Vec<_> = (0..500).map(|_| noise()).collect();
        let sparse: Vec<_> = dense.iter().map(|sample| (sample >> 6) * 3).collect();
        for other in [&dense, &sparse] {
            let frame = encode(&[&sparse, other], 16, &Settings::fast());
            for length in 0..frame.len().min(100) {
                decode(&frame[..length], 2, 500, 16);
            }
            for at in 0..frame.len().min(300) {
                for flip in [0x01, 0x80, 0xFF] {
                    let mut damaged = frame.clone();
                    damaged[at] ^= flip;
                    decode(&damaged, 2, 500, 16);
                }
            }
        }
    }

    #[test]
    fn samples_outside_the_bit_depth_are_rejected() {
        let frame = encode(&[&[70_000; 10]], 24, &Settings::fast());
        assert!(decode(&frame, 1, 10, 24).is_some());
        assert!(decode(&frame, 1, 10, 16).is_none());
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn all_processors_give_the_same_frame() {
        let mut state = 1_u32;
        let mut noise = |bits: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as i32 >> (32 - bits)
        };
        for bits in [8, 16, 20, 24] {
            let left: Vec<_> = (0..20_000)
                .map(|i| noise(1 + i / 2_000 % (bits - 1)))
                .collect();
            let right: Vec<_> = left.iter().map(|s| s / 2 + noise(4)).collect();
            for settings in [Settings::fast(), Settings::normal(), Settings::max()] {
                let encode = || encode(&[&left, &right], bits, &settings);
                let frame = encode();
                assert!(simd::with_plain_version(encode) == frame);
                let decode = || decode(&frame, 2, left.len(), bits).unwrap();
                let decoded = decode();
                assert!(decoded == [&left[..], &right[..]]);
                assert!(simd::with_plain_version(decode) == decoded);
            }
        }
    }
}
