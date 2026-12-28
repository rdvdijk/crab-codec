//! Frames: stretches of audio that can be decoded without any other data.

use crate::coder::{Coder, RangeDecoder, RangeEncoder};
use crate::least_squares::{BLOCK, PADDING, PREDICTION_BITS};
use crate::packed::{Packing, read_sample};
use crate::predictor::{MeasureErrors, Predictor, ScaleChooser};
use crate::residual::ResidualModel;
use crate::settings::{Filter, Settings};
use crate::simd::{self, Kernels, Task};
use crate::sparse::UsedValues;
use std::ops::{Range, RangeInclusive};

const VERBATIM: u8 = 0;
const COMPRESSED: u8 = 1;
/// All samples of each channel have the same value.
const CONSTANT: u8 = 2;
const CONSTANT_BYTES: usize = 3;

/// Flag in a channel's scale byte: the channel is renumbered with [`UsedValues`].
const SPARSE: u8 = 0x80;

/// Samples per channel that are unpacked at a time. The predictors need no more than
/// [`PADDING`] earlier ones.
const WINDOW: usize = 4096;
const _: () = assert!(WINDOW.is_multiple_of(BLOCK));

/// Encodes packed samples of at most 24 bits.
pub fn encode_frame(data: &[u8], packing: Packing, settings: &Settings) -> Vec<u8> {
    assert!((1..=24).contains(&packing.bits), "unsupported bit depth");
    assert!(settings.is_valid(), "unsupported settings");

    let mut moments = data.chunks_exact(packing.moment_bytes());
    let first = moments.next().expect("frames are not empty");
    if moments.all(|moment| moment == first) {
        let mut out = vec![CONSTANT];
        for value in packing.unpack(first) {
            out.extend(&value.to_le_bytes()[..CONSTANT_BYTES]);
        }
        return out;
    }
    let compressed = encode_compressed(data, packing, settings);
    if compressed.len() <= data.len() {
        return compressed;
    }
    let mut out = Vec::with_capacity(1 + data.len());
    out.push(VERBATIM);
    for channel in 0..packing.channels {
        let samples = packing.channel(data, channel);
        out.extend(samples.flat_map(|s| s.to_le_bytes().into_iter().take(packing.sample_bytes())));
    }
    out
}

fn encode_compressed(data: &[u8], packing: Packing, settings: &Settings) -> Vec<u8> {
    let used = packing.unpack(data).fold(0, |used, s| used | s);
    let unused_bits = used.trailing_zeros();
    let mut header = vec![COMPRESSED, unused_bits as u8, settings.filters.len() as u8];
    for filter in &settings.filters {
        header.extend(filter.taps.to_le_bytes());
        header.extend(filter.rate.to_le_bytes());
    }

    let mut audio = Audio {
        data,
        packing,
        unused_bits,
        used_values: vec![None; packing.channels],
    };
    let dense = audio.encode(header.clone(), settings);
    for (channel, used) in audio.used_values.iter_mut().enumerate() {
        let samples = packing.channel(data, channel);
        *used = UsedValues::find(samples.map(|sample| sample >> unused_bits));
    }
    if audio.used_values.iter().all(Option::is_none) {
        return dense;
    }
    let sparse = audio.encode(header, settings);
    if sparse.len() < dense.len() {
        sparse
    } else {
        dense
    }
}

/// The samples of a frame, with the changes that are made to them before they are predicted.
struct Audio<'a> {
    data: &'a [u8],
    packing: Packing,
    unused_bits: u32,
    /// For each channel.
    used_values: Vec<Option<UsedValues>>,
}

impl Audio<'_> {
    fn encode(&self, mut out: Vec<u8>, settings: &Settings) -> Vec<u8> {
        let limit = 1 << (self.packing.bits - self.unused_bits - 1);
        let samples = self.data.len() / self.packing.moment_bytes();
        let mut scales = Vec::with_capacity(self.packing.channels);
        for pair in pairs(self.packing.channels) {
            let mut choosers: Vec<_> = pair
                .clone()
                .map(|i| ScaleChooser::new(i % 2 == 1))
                .collect();
            let mut windows = Windows::new(pair.len());
            for start in (0..samples).step_by(WINDOW) {
                if start > 0 {
                    windows.advance();
                    choosers.iter_mut().for_each(ScaleChooser::move_window);
                }
                self.unpack(pair.clone(), start, &mut windows);
                for (i, chooser) in choosers.iter_mut().enumerate() {
                    simd::run(MeasureErrors {
                        chooser,
                        own: &windows.0[i],
                        other: windows.0.get(i ^ 1).map(Vec::as_slice),
                        limit,
                    });
                }
            }
            scales.extend(choosers.iter().map(ScaleChooser::scale));
        }
        let flags = scales.iter().zip(&self.used_values);
        out.extend(flags.map(|(scale, used)| scale | if used.is_some() { SPARSE } else { 0 }));

        let mut coder = RangeEncoder::new(out);
        for used in self.used_values.iter().flatten() {
            UsedValues::code(&mut coder, Some(used), limit, samples);
        }
        for pair in pairs(self.packing.channels) {
            let mut states = states(settings, &scales[pair.clone()]);
            let mut windows = Windows::new(pair.len());
            for start in (0..samples).step_by(WINDOW) {
                if start > 0 {
                    windows.advance();
                    states.iter_mut().for_each(|(p, _)| p.move_window());
                }
                self.unpack(pair.clone(), start, &mut windows);
                simd::run(CodeWindows {
                    coder: &mut coder,
                    windows: &mut windows,
                    states: &mut states,
                    limit,
                });
            }
        }
        coder.finish()
    }

    /// Adds the samples from `start` to windows without new samples.
    fn unpack(&self, pair: Range<usize>, start: usize, windows: &mut Windows) {
        let data = &self.data[start * self.packing.moment_bytes()..];
        for (channel, window) in pair.zip(&mut windows.0) {
            let samples = self.packing.channel(data, channel).take(WINDOW);
            let samples = samples.map(|sample| sample >> self.unused_bits);
            match &self.used_values[channel] {
                Some(used) => window.extend(samples.map(|sample| used.number(sample))),
                None => window.extend(samples),
            }
        }
    }
}

/// Channels that are predicted from each other. The last one may be alone.
fn pairs(channels: usize) -> impl Iterator<Item = Range<usize>> {
    (0..channels)
        .step_by(2)
        .map(move |first| first..channels.min(first + 2))
}

/// A part of one or two channels: the [`PADDING`] samples before it, then at most [`WINDOW`] new
/// ones.
struct Windows(Vec<Vec<i32>>);

impl Windows {
    fn new(channels: usize) -> Self {
        let window = || {
            let mut window = Vec::with_capacity(PADDING + WINDOW);
            window.resize(PADDING, 0);
            window
        };
        Self((0..channels).map(|_| window()).collect())
    }

    /// Makes room for new samples.
    fn advance(&mut self) {
        for window in &mut self.0 {
            window.drain(..window.len() - PADDING);
        }
    }
}

type State = (Predictor, ResidualModel);

fn states(settings: &Settings, scales: &[u8]) -> Vec<State> {
    let scales = scales.iter().enumerate();
    scales
        .map(|(i, &scale)| {
            let predictor = Predictor::new(settings, i == 1, scale.into());
            (predictor, ResidualModel::new())
        })
        .collect()
}

/// The most bytes that [`encode_frame`] can produce.
pub fn max_frame_bytes(channels: usize, samples: usize, bits: u32) -> usize {
    let verbatim = samples * bits.div_ceil(8) as usize;
    1 + channels * verbatim.max(CONSTANT_BYTES)
}

/// Decodes a frame with the given number of samples per channel into packed samples.
///
/// Returns `None` if the payload is invalid. `out` must be empty.
pub fn decode_frame(
    payload: &[u8],
    out: &mut Vec<u8>,
    packing: Packing,
    samples: usize,
) -> Option<()> {
    let mut input = Input(payload);
    let range = sample_range(packing.bits);
    match input.byte()? {
        CONSTANT => {
            let bytes = input.take(packing.channels * CONSTANT_BYTES)?;
            let values: Vec<_> = bytes.chunks(CONSTANT_BYTES).map(read_sample).collect();
            // Checked first, because the samples can take much more memory than the payload.
            if !values.iter().all(|value| range.contains(value)) {
                return None;
            }
            let mut moment = Vec::new();
            packing.pack(&values, &mut moment);
            for _ in 0..samples {
                out.extend(&moment);
            }
            Some(())
        }
        VERBATIM => {
            let bytes = samples.checked_mul(packing.sample_bytes())?;
            let data = input.take(packing.channels.checked_mul(bytes)?)?;
            if !packing.unpack(data).all(|sample| range.contains(&sample)) {
                return None;
            }
            out.resize(data.len(), 0);
            for (channel, data) in data.chunks_exact(bytes).enumerate() {
                packing.set_channel(out, channel, packing.unpack(data));
            }
            Some(())
        }
        COMPRESSED => decode_compressed(input, out, packing, samples),
        _ => None,
    }
}

pub fn sample_range(bits: u32) -> RangeInclusive<i32> {
    let limit = 1 << (bits - 1);
    -limit..=limit - 1
}

fn decode_compressed(
    mut input: Input,
    out: &mut Vec<u8>,
    packing: Packing,
    samples: usize,
) -> Option<()> {
    let unused_bits = u32::from(input.byte()?);
    if unused_bits >= packing.bits {
        return None;
    }
    let limit = 1 << (packing.bits - unused_bits - 1);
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
    let flags = input.take(packing.channels)?;
    let scales: Vec<_> = flags.iter().map(|flags| flags & !SPARSE).collect();
    if !settings.is_valid() || scales.iter().any(|&scale| scale > 32) {
        return None;
    }

    let mut coder = RangeDecoder::new(input.0);
    let mut used_values = Vec::with_capacity(packing.channels);
    for flags in flags {
        used_values.push(if flags & SPARSE == 0 {
            None
        } else {
            Some(UsedValues::code(&mut coder, None, limit, samples)?)
        });
    }
    out.resize(samples * packing.moment_bytes(), 0);
    for pair in pairs(packing.channels) {
        let mut states = states(&settings, &scales[pair.clone()]);
        let mut windows = Windows::new(pair.len());
        for (i, part) in out.chunks_mut(WINDOW * packing.moment_bytes()).enumerate() {
            if i > 0 {
                windows.advance();
                states.iter_mut().for_each(|(p, _)| p.move_window());
            }
            for window in &mut windows.0 {
                window.resize(PADDING + part.len() / packing.moment_bytes(), 0);
            }
            simd::run(CodeWindows {
                coder: &mut coder,
                windows: &mut windows,
                states: &mut states,
                limit,
            });
            for (channel, window) in pair.clone().zip(&windows.0) {
                let samples = window[PADDING..].iter();
                match &used_values[channel] {
                    Some(used) => {
                        let samples = samples.map(|&sample| used.value(sample) << unused_bits);
                        packing.set_channel(part, channel, samples);
                    }
                    None => {
                        let samples = samples.map(|&sample| sample << unused_bits);
                        packing.set_channel(part, channel, samples);
                    }
                }
            }
        }
    }
    Some(())
}

/// Codes the new samples in one window, or in two that are predicted from each other.
///
/// The encoder leaves the samples as they are and the decoder fills them in.
struct CodeWindows<'a, C> {
    coder: &'a mut C,
    windows: &'a mut Windows,
    states: &'a mut [State],
    limit: i64,
}

impl<C: Coder> Task for CodeWindows<'_, C> {
    type Output = ();

    #[inline(always)]
    fn run<K: Kernels>(self, kernels: K) {
        let Self {
            coder,
            windows: Windows(channels),
            states,
            limit,
        } = self;
        for at in PADDING..channels[0].len() {
            for (i, (predictor, residuals)) in states.iter_mut().enumerate() {
                let [first, rest @ ..] = &mut channels[..] else {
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
        let packing = Packing {
            channels: channels.len(),
            bits,
        };
        let mut data = vec![0; channels[0].len() * packing.moment_bytes()];
        for (i, channel) in channels.iter().enumerate() {
            packing.set_channel(&mut data, i, channel.iter().copied());
        }
        encode_frame(&data, packing, settings)
    }

    fn decode(payload: &[u8], channels: usize, samples: usize, bits: u32) -> Option<Vec<Vec<i32>>> {
        let packing = Packing { channels, bits };
        let mut data = Vec::new();
        decode_frame(payload, &mut data, packing, samples)?;
        let channel = |i| packing.channel(&data, i).collect();
        Some((0..channels).map(channel).collect())
    }

    #[test]
    fn every_length_around_a_window_works() {
        let samples: Vec<_> = (0..2 * WINDOW as i32 + 100).map(|i| i * i % 1000).collect();
        for length in [1, 16, 63, 65, WINDOW - 1, WINDOW, WINDOW + 1, 2 * WINDOW] {
            for channels in [1, 2, 3] {
                let channels: Vec<_> = (0..channels).map(|i| &samples[i..i + length]).collect();
                let frame = encode(&channels, 16, &Settings::fast());
                let decoded = decode(&frame, channels.len(), length, 16).unwrap();
                assert!(decoded == channels);
            }
        }
    }

    #[test]
    fn every_kind_of_frame_comes_back() {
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
