//! Frames: stretches of audio that can be decoded without any other data.

use crate::coder::{Coder, Decoder, Encoder};
use crate::least_squares::{PADDING, PREDICTION_BITS};
use crate::predictor::{Predictor, choose_scale};
use crate::residual::ResidualModel;
use crate::settings::{Filter, Settings};
use crate::sparse::UsedValues;
use std::fmt;

const VERBATIM: u8 = 0;
const COMPRESSED: u8 = 1;
/// All samples of each channel have the same value.
const CONSTANT: u8 = 2;

/// Flag in a channel's scale byte: the channel is renumbered with [`UsedValues`].
const SPARSE: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    Invalid,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the frame is incomplete",
            Self::Invalid => "the frame contains invalid values",
        })
    }
}

impl std::error::Error for DecodeError {}

/// Encodes channels of equal length whose samples fit in `bits`, at most 24.
pub fn encode_frame(channels: &[&[i32]], bits: u32, settings: &Settings) -> Vec<u8> {
    assert!((1..=24).contains(&bits), "unsupported bit depth");
    assert!(settings.is_valid(), "unsupported settings");
    assert!(
        channels
            .windows(2)
            .all(|pair| pair[0].len() == pair[1].len()),
        "channels differ in length"
    );

    if channels.iter().all(|c| c.windows(2).all(|w| w[0] == w[1])) {
        let mut out = vec![CONSTANT];
        for channel in channels {
            let value = channel.first().copied().unwrap_or(0);
            out.extend(&value.to_le_bytes()[..3]);
        }
        return out;
    }
    let compressed = encode_compressed(channels, bits, settings);
    let bytes = bits.div_ceil(8) as usize;
    let samples = channels.iter().map(|channel| channel.len()).sum::<usize>();
    if compressed.len() <= samples * bytes {
        return compressed;
    }
    let mut out = vec![VERBATIM];
    for sample in channels.iter().copied().flatten() {
        out.extend(&sample.to_le_bytes()[..bytes]);
    }
    out
}

fn encode_compressed(channels: &[&[i32]], bits: u32, settings: &Settings) -> Vec<u8> {
    let used = channels
        .iter()
        .copied()
        .flatten()
        .fold(0, |used, s| used | s);
    let unused_bits = used.trailing_zeros();
    let limit = 1 << (bits - unused_bits - 1);
    let channels: Vec<Vec<_>> = channels
        .iter()
        .map(|channel| channel.iter().map(|sample| sample >> unused_bits).collect())
        .collect();

    let mut header = vec![COMPRESSED, unused_bits as u8, settings.filters.len() as u8];
    for filter in &settings.filters {
        header.extend(filter.taps.to_le_bytes());
        header.extend(filter.rate.to_le_bytes());
    }
    let encode = |used_values: &[Option<UsedValues>]| {
        encode_samples(header.clone(), &channels, used_values, settings, limit)
    };

    let dense = encode(&vec![None; channels.len()]);
    let used_values: Vec<_> = channels.iter().map(|c| UsedValues::find(c)).collect();
    if used_values.iter().all(Option::is_none) {
        return dense;
    }
    let sparse = encode(&used_values);
    if sparse.len() < dense.len() {
        sparse
    } else {
        dense
    }
}

fn encode_samples(
    mut out: Vec<u8>,
    channels: &[Vec<i32>],
    used_values: &[Option<UsedValues>],
    settings: &Settings,
    limit: i64,
) -> Vec<u8> {
    let mut padded: Vec<Vec<_>> = channels
        .iter()
        .zip(used_values)
        .map(|(channel, used)| {
            let samples = channel.iter().map(|&sample| match used {
                Some(used) => used.number(sample),
                None => sample,
            });
            [0; PADDING].into_iter().chain(samples).collect()
        })
        .collect();

    let mut scales = Vec::with_capacity(padded.len());
    for pair in padded.chunks(2) {
        match pair {
            [left, right] => {
                scales.push(choose_scale(left, Some(right), false, limit) as u8);
                scales.push(choose_scale(right, Some(left), true, limit) as u8);
            }
            [single] => scales.push(choose_scale(single, None, false, limit) as u8),
            _ => unreachable!(),
        }
    }
    let flags = scales.iter().zip(used_values);
    out.extend(flags.map(|(scale, used)| scale | if used.is_some() { SPARSE } else { 0 }));

    let mut coder = Encoder::new(out);
    for used in used_values.iter().flatten() {
        UsedValues::code(&mut coder, Some(used), limit);
    }
    for (pair, scales) in padded.chunks_mut(2).zip(scales.chunks(2)) {
        code_pair(&mut coder, pair, settings, scales, limit);
    }
    coder.finish()
}

/// Decodes a frame with the given number of channels, samples per channel and bits per sample.
pub fn decode_frame(
    data: &[u8],
    channels: usize,
    samples: usize,
    bits: u32,
) -> Result<Vec<Vec<i32>>, DecodeError> {
    if !(1..=24).contains(&bits) {
        return Err(DecodeError::Invalid);
    }
    let mut input = Input(data);
    match input.byte()? {
        CONSTANT => (0..channels)
            .map(|_| Ok(vec![read_sample(input.take(3)?); samples]))
            .collect(),
        VERBATIM => {
            let bytes = bits.div_ceil(8) as usize;
            (0..channels)
                .map(|_| {
                    let data =
                        input.take(samples.checked_mul(bytes).ok_or(DecodeError::Invalid)?)?;
                    Ok(data.chunks_exact(bytes).map(read_sample).collect())
                })
                .collect()
        }
        COMPRESSED => decode_compressed(input, channels, samples, bits),
        _ => Err(DecodeError::Invalid),
    }
}

fn decode_compressed(
    mut input: Input,
    channels: usize,
    samples: usize,
    bits: u32,
) -> Result<Vec<Vec<i32>>, DecodeError> {
    let unused_bits = u32::from(input.byte()?);
    if unused_bits >= bits {
        return Err(DecodeError::Invalid);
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
    let flags = input.take(channels)?;
    let scales: Vec<_> = flags.iter().map(|flags| flags & !SPARSE).collect();
    if !settings.is_valid() || scales.iter().any(|&scale| scale > 32) {
        return Err(DecodeError::Invalid);
    }

    let mut coder = Decoder::new(input.0);
    let mut used_values = Vec::with_capacity(channels);
    for flags in flags {
        used_values.push(if flags & SPARSE == 0 {
            None
        } else {
            Some(UsedValues::code(&mut coder, None, limit).ok_or(DecodeError::Invalid)?)
        });
    }
    let mut decoded = vec![vec![0; PADDING + samples]; channels];
    for (pair, scales) in decoded.chunks_mut(2).zip(scales.chunks(2)) {
        code_pair(&mut coder, pair, &settings, scales, limit);
    }
    for (channel, used) in decoded.iter_mut().zip(&used_values) {
        channel.drain(..PADDING);
        for sample in channel {
            if let Some(used) = used {
                *sample = used.value(*sample);
            }
            *sample <<= unused_bits;
        }
    }
    Ok(decoded)
}

/// Codes one channel, or two that are predicted from each other.
///
/// The encoder leaves the samples as they are and the decoder fills them in.
fn code_pair(
    coder: &mut impl Coder,
    channels: &mut [Vec<i32>],
    settings: &Settings,
    scales: &[u8],
    limit: i64,
) {
    let mut states: Vec<_> = scales
        .iter()
        .enumerate()
        .map(|(i, &scale)| {
            let predictor = Predictor::new(settings, i == 1, scale.into());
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
            predictor.update(own, other, at);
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
    fn take(&mut self, count: usize) -> Result<&'a [u8], DecodeError> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
}
