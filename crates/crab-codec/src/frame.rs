//! Frames: stretches of audio that can be decoded without any other data.

use crate::adaptive::{self, CodeWindows};
use crate::amplified::{self, Amplifier, Corrections, Found, Gain};
use crate::ans::{AnsDecoder, AnsEncoder};
use crate::coder::{Coder, RangeDecoder, RangeEncoder};
use crate::fit;
use crate::packed::{Packing, read_sample};
use crate::settings::{Adaptive, Filter, Settings, Solver};
use crate::simd;
use crate::sparse::UsedValues;
use crate::stored::{self, Averages, CodePart};
use std::ops::RangeInclusive;

const VERBATIM: u8 = 0;
const ADAPTIVE: u8 = 1;
/// All samples of each channel have the same value.
const CONSTANT: u8 = 2;
const CONSTANT_BYTES: usize = 3;
const STORED: u8 = 3;

/// Kinds of channels in a compressed frame.
const DENSE: u8 = 0;
/// Renumbered with [`UsedValues`].
const SPARSE: u8 = 1;
/// Divided by a [`Gain`].
const AMPLIFIED: u8 = 2;
/// The same as the channel before it, so nothing else is stored.
const COPIED: u8 = 3;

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
    let mut used = 0;
    for sample in packing.unpack(data) {
        used |= sample;
        if used & 1 == 1 {
            break;
        }
    }
    let unused_bits = used.trailing_zeros();
    let limit = limit(packing, unused_bits);
    let samples = |channel| packing.channel(data, channel).map(|s| s >> unused_bits);
    let with = |find: &dyn Fn(usize) -> Option<Numbering>| {
        let numbering = |channel| {
            if channel > 0 && samples(channel).eq(samples(channel - 1)) {
                return Numbering::Copied;
            }
            find(channel).unwrap_or(Numbering::Dense)
        };
        Changes {
            packing,
            unused_bits,
            numberings: (0..packing.channels).map(numbering).collect(),
        }
    };
    let used: Vec<_> = (0..packing.channels)
        .map(|channel| UsedValues::find(samples(channel)))
        .collect();
    let missing = |channel: usize| used[channel].as_ref().map_or(0.0, |&(_, saved)| saved);
    let gains: Vec<_> = (0..packing.channels)
        .map(|channel| amplified::find(samples(channel), limit, missing(channel)))
        .collect();
    let certain = |channel: usize| match gains[channel] {
        [Some(found), None] | [None, Some(found)] if found.is_certain(missing(channel)) => {
            Some(found)
        }
        _ => None,
    };
    let amplified = |found: Option<Found>| found.map(|found| Numbering::Amplified(found.gain));
    let unchanged = with(&|channel| amplified(certain(channel)));
    if (0..gains.len()).all(|channel| certain(channel).is_some()) {
        return encode(data, &unchanged, settings);
    }

    let listed = |channel: usize| {
        let (values, _) = used[channel].clone()?;
        Some(Numbering::Sparse(values))
    };
    let mut candidates = vec![unchanged];
    if used.iter().any(Option::is_some) {
        candidates.push(with(&listed));
    }
    for which in 0..2 {
        if gains.iter().any(|gains| gains[which].is_some()) {
            candidates.push(with(&|channel| {
                amplified(gains[channel][which].or(certain(channel)))
            }));
        }
    }
    // Skipped values can be chance, and smaller numbers can be harder to predict.
    let best = choose(data, &candidates, settings);
    encode(data, &candidates[best], settings)
}

/// The candidate that gives the smallest frame.
fn choose(data: &[u8], candidates: &[Changes], settings: &Settings) -> usize {
    if candidates.len() == 1 {
        return 0;
    }
    // Much quicker than the real settings, and almost as good at telling what is best.
    let quick = match settings {
        Settings::Stored => Settings::Stored,
        Settings::Adaptive(settings) => Settings::Adaptive(Adaptive {
            solvers: settings.solvers.iter().copied().take(1).collect(),
            filters: Vec::new(),
        }),
    };
    let moment_bytes = candidates[0].packing.moment_bytes();
    let parts = some_parts(data, moment_bytes);
    let scale = data.len() as f64 / parts.len() as f64;
    let size = |candidate: &Changes| {
        let description =
            |data: &[u8]| candidate.description_size(data.len() / moment_bytes) as f64;
        let samples = encode(&parts, candidate, &quick).len() as f64 - description(&parts);
        description(data) + samples * scale
    };
    let sizes: Vec<_> = candidates.iter().map(size).collect();
    (0..sizes.len())
        .min_by(|&a, &b| sizes[a].total_cmp(&sizes[b]))
        .expect("there is at least one")
}

/// A quarter of the samples, in parts from everywhere in the frame. All samples of a short frame.
fn some_parts(data: &[u8], moment_bytes: usize) -> Vec<u8> {
    const PART: usize = 1 << 12;
    let parts = data.chunks(PART * moment_bytes);
    let every = if parts.len() < 16 { 1 } else { 4 };
    parts.step_by(every).flatten().copied().collect()
}

fn encode(data: &[u8], changes: &Changes, settings: &Settings) -> Vec<u8> {
    let audio = Audio { data, changes };
    match settings {
        Settings::Stored => audio.encode_stored(),
        Settings::Adaptive(settings) => audio.encode_adaptive(settings),
    }
}

/// How the samples of a channel were made smaller before they were predicted.
enum Numbering {
    Dense,
    Sparse(UsedValues),
    Amplified(Gain),
    Copied,
}

impl Numbering {
    fn kind(&self) -> u8 {
        match self {
            Self::Dense => DENSE,
            Self::Sparse(_) => SPARSE,
            Self::Amplified(_) => AMPLIFIED,
            Self::Copied => COPIED,
        }
    }

    fn write(&self, coder: &mut impl Coder, limit: i64, samples: usize) {
        match self {
            Self::Dense | Self::Copied => {}
            Self::Sparse(used) => {
                UsedValues::code(coder, Some(used), limit, samples);
            }
            Self::Amplified(gain) => {
                Gain::code(coder, Some(gain));
            }
        }
    }

    /// Returns `None` if the input is invalid.
    fn read(coder: &mut impl Coder, kind: u8, limit: i64, samples: usize) -> Option<Self> {
        Some(match kind {
            DENSE => Self::Dense,
            SPARSE => Self::Sparse(UsedValues::code(coder, None, limit, samples)?),
            COPIED => Self::Copied,
            _ => Self::Amplified(Gain::code(coder, None)?),
        })
    }
}

/// What was changed in the samples of a frame before they were predicted.
struct Changes {
    packing: Packing,
    unused_bits: u32,
    /// For each channel.
    numberings: Vec<Numbering>,
}

impl Changes {
    fn kinds(&self) -> impl Iterator<Item = u8> {
        self.numberings.iter().map(Numbering::kind)
    }

    fn is_described(&self) -> bool {
        self.kinds().any(has_description)
    }

    /// The number of bytes that describe the changes in a frame.
    fn description_size(&self, samples: usize) -> usize {
        let mut coder = RangeEncoder::new(Vec::new());
        for numbering in &self.numberings {
            numbering.write(&mut coder, self.limit(), samples);
        }
        coder.finish().len()
    }

    fn limit(&self) -> i64 {
        limit(self.packing, self.unused_bits)
    }

    /// Channels that are predicted from each other. The last one may be alone.
    fn pairs(&self) -> Vec<Vec<usize>> {
        let is_coded = |&channel: &usize| !matches!(self.numberings[channel], Numbering::Copied);
        let coded: Vec<_> = (0..self.numberings.len()).filter(is_coded).collect();
        coded.chunks(2).map(Vec::from).collect()
    }

    /// Fills in the channels that are the same as the one before.
    fn copy_channels(&self, out: &mut [u8]) {
        let size = self.packing.sample_bytes();
        for (channel, numbering) in self.numberings.iter().enumerate() {
            if matches!(numbering, Numbering::Copied) {
                let start = channel * size;
                for moment in out.chunks_exact_mut(self.packing.moment_bytes()) {
                    moment.copy_within(start - size..start, start);
                }
            }
        }
    }

    /// One for each channel that was amplified.
    fn corrections(&self, pair: &[usize]) -> Vec<Option<(Amplifier, Corrections)>> {
        let corrections = |numbering: &Numbering| match numbering {
            Numbering::Amplified(gain) => Some((gain.amplifier(self.limit()), Corrections::new())),
            _ => None,
        };
        pair.iter()
            .map(|&i| corrections(&self.numberings[i]))
            .collect()
    }

    /// Codes where the samples that start `data` differ from the amplified numbers in `windows`.
    fn write_corrections(
        &self,
        coder: &mut impl Coder,
        corrections: &mut [Option<(Amplifier, Corrections)>],
        pair: &[usize],
        windows: &Windows,
        data: &[u8],
    ) {
        for (lane, (channel, corrections)) in pair.iter().copied().zip(corrections).enumerate() {
            let Some((amplifier, corrections)) = corrections else {
                continue;
            };
            coder.set_lane(lane);
            let numbers = windows.channels[lane][windows.padding..].iter();
            let coded = numbers.zip(self.packing.channel(data, channel));
            let coded = coded.map(|(&number, sample)| {
                let amplified = amplifier.amplify(number);
                let sample = i64::from(sample >> self.unused_bits);
                let correction = (sample - amplified.value) as i32;
                (number, amplified, correction)
            });
            let any = coded.clone().any(|(.., correction)| correction != 0);
            if corrections.code_any(coder, any) {
                for (number, amplified, correction) in coded {
                    corrections.code(coder, number, &amplified, correction);
                }
            }
        }
    }

    /// Undoes the changes and packs the samples of a pair into `out`.
    fn undo(
        &self,
        coder: &mut impl Coder,
        corrections: &mut [Option<(Amplifier, Corrections)>],
        pair: &[usize],
        windows: &Windows,
        out: &mut [u8],
    ) {
        let limit = self.limit();
        for (lane, (channel, corrections)) in pair.iter().copied().zip(corrections).enumerate() {
            let numbers = windows.channels[lane][windows.padding..].iter();
            let shift = |sample: i32| sample << self.unused_bits;
            if let Some((amplifier, corrections)) = corrections {
                coder.set_lane(lane);
                let any = corrections.code_any(coder, false);
                let samples = numbers.map(|&number| {
                    let amplified = amplifier.amplify(number);
                    let correction = if any {
                        corrections.code(coder, number, &amplified, 0)
                    } else {
                        0
                    };
                    let sample = amplified.value + i64::from(correction);
                    // Only damaged input can exceed the limit.
                    shift(sample.clamp(-limit, limit - 1) as i32)
                });
                self.packing.set_channel(out, channel, samples);
            } else if let Numbering::Sparse(used) = &self.numberings[channel] {
                let samples = numbers.map(|&number| shift(used.value(number)));
                self.packing.set_channel(out, channel, samples);
            } else {
                let samples = numbers.map(|&sample| shift(sample));
                self.packing.set_channel(out, channel, samples);
            }
        }
    }
}

struct Audio<'a> {
    data: &'a [u8],
    changes: &'a Changes,
}

impl Audio<'_> {
    fn samples(&self) -> usize {
        self.data.len() / self.changes.packing.moment_bytes()
    }

    fn encode_stored(&self) -> Vec<u8> {
        let mut out = vec![STORED, self.changes.unused_bits as u8];
        out.extend(self.changes.kinds());

        let (limit, samples) = (self.changes.limit(), self.samples());
        let mut coder =
            AnsEncoder::new(stored::TYPICAL_STEPS * self.changes.packing.channels.min(2));
        if self.changes.is_described() {
            for numbering in &self.changes.numberings {
                numbering.write(&mut coder, limit, samples);
            }
            coder.finish_run(1, &mut out);
        }
        for pair in &self.changes.pairs() {
            let mut averages = vec![Averages::default(); pair.len()];
            let mut corrections = self.changes.corrections(pair);
            let mut windows = Windows::new(pair.len(), stored::PADDING, stored::PART);
            for start in (0..samples).step_by(stored::PART) {
                windows.advance();
                let data = &self.data[start * self.changes.packing.moment_bytes()..];
                self.unpack(pair, data, &mut windows);
                let blocks = fit::find_blocks(&windows.channels);
                let coded = simd::run(CodePart {
                    coder,
                    windows: &mut windows.channels,
                    averages: &mut averages,
                    limit: limit as i32,
                    blocks: &blocks,
                });
                coder = coded.expect("the encoder makes only valid choices");
                self.changes
                    .write_corrections(&mut coder, &mut corrections, pair, &windows, data);
                coder.finish_run(pair.len(), &mut out);
            }
        }
        out
    }

    fn encode_adaptive(&self, settings: &Adaptive) -> Vec<u8> {
        let mut out = vec![
            ADAPTIVE,
            self.changes.unused_bits as u8,
            settings.solvers.len() as u8,
        ];
        for solver in &settings.solvers {
            out.extend([solver.samples, solver.block, solver.memory]);
        }
        out.push(settings.filters.len() as u8);
        for filter in &settings.filters {
            for field in [filter.taps, filter.other_taps, filter.rate] {
                out.extend(field.to_le_bytes());
            }
        }
        out.extend(self.changes.kinds());

        let (limit, samples) = (self.changes.limit(), self.samples());
        let mut coder = RangeEncoder::new(out);
        for numbering in &self.changes.numberings {
            numbering.write(&mut coder, limit, samples);
        }
        for pair in &self.changes.pairs() {
            let mut states = adaptive::states(settings, pair.len());
            let mut corrections = self.changes.corrections(pair);
            let mut windows = Windows::new(pair.len(), adaptive::PADDING, adaptive::WINDOW);
            for start in (0..samples).step_by(adaptive::WINDOW) {
                windows.advance();
                let data = &self.data[start * self.changes.packing.moment_bytes()..];
                self.unpack(pair, data, &mut windows);
                simd::run(CodeWindows {
                    coder: &mut coder,
                    windows: &mut windows.channels,
                    states: &mut states,
                    limit,
                });
                self.changes
                    .write_corrections(&mut coder, &mut corrections, pair, &windows, data);
            }
        }
        coder.finish()
    }

    /// Adds the samples that start `data` to windows without new samples.
    fn unpack(&self, pair: &[usize], data: &[u8], windows: &mut Windows) {
        let Changes {
            packing,
            unused_bits,
            numberings,
        } = &self.changes;
        for (channel, window) in pair.iter().copied().zip(&mut windows.channels) {
            let samples = packing.channel(data, channel).take(windows.length);
            let samples = samples.map(|sample| sample >> unused_bits);
            match &numberings[channel] {
                Numbering::Dense | Numbering::Copied => window.extend(samples),
                Numbering::Sparse(used) => window.extend(samples.map(|s| used.number(s))),
                Numbering::Amplified(gain) => {
                    let amplifier = gain.amplifier(self.changes.limit());
                    window.extend(samples.map(|sample| amplifier.number(sample)));
                }
            }
        }
    }
}

/// A part of one or two channels: the `padding` samples before it, then at most `length` new ones.
struct Windows {
    channels: Vec<Vec<i32>>,
    padding: usize,
    length: usize,
}

impl Windows {
    fn new(channels: usize, padding: usize, length: usize) -> Self {
        let window = || {
            let mut window = Vec::with_capacity(padding + length);
            window.resize(padding, 0);
            window
        };
        Self {
            channels: (0..channels).map(|_| window()).collect(),
            padding,
            length,
        }
    }

    /// Makes room for new samples.
    fn advance(&mut self) {
        for window in &mut self.channels {
            window.drain(..window.len() - self.padding);
        }
    }

    /// Makes room for new samples, and adds zeros in their place.
    fn advance_empty(&mut self, samples: usize) {
        self.advance();
        for window in &mut self.channels {
            window.resize(self.padding + samples, 0);
        }
    }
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
            input.0.is_empty().then_some(())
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
            input.0.is_empty().then_some(())
        }
        ADAPTIVE => decode_adaptive(input, out, packing, samples),
        STORED => decode_stored(input, out, packing, samples),
        _ => None,
    }
}

pub fn sample_range(bits: u32) -> RangeInclusive<i32> {
    let limit = 1 << (bits - 1);
    -limit..=limit - 1
}

/// Samples without their unused bits are in `-limit..limit`.
fn limit(packing: Packing, unused_bits: u32) -> i64 {
    1 << (packing.bits - unused_bits - 1)
}

/// Reads the unused bits, and gives the limit of the samples without them.
fn read_unused_bits(input: &mut Input, packing: Packing) -> Option<(u32, i64)> {
    let unused_bits = u32::from(input.byte()?);
    (unused_bits < packing.bits).then(|| (unused_bits, limit(packing, unused_bits)))
}

fn read_kinds<'a>(input: &mut Input<'a>, packing: Packing) -> Option<&'a [u8]> {
    let kinds = input.take(packing.channels)?;
    let known = kinds
        .iter()
        .all(|kind| matches!(*kind, DENSE | SPARSE | AMPLIFIED | COPIED));
    (known && kinds[0] != COPIED).then_some(kinds)
}

/// Whether more about a channel is stored before the samples.
fn has_description(kind: u8) -> bool {
    matches!(kind, SPARSE | AMPLIFIED)
}

fn read_numberings(
    coder: &mut impl Coder,
    kinds: &[u8],
    limit: i64,
    samples: usize,
) -> Option<Vec<Numbering>> {
    let read = |&kind| Numbering::read(coder, kind, limit, samples);
    kinds.iter().map(read).collect()
}

fn decode_stored(
    mut input: Input,
    out: &mut Vec<u8>,
    packing: Packing,
    samples: usize,
) -> Option<()> {
    let (unused_bits, limit) = read_unused_bits(&mut input, packing)?;
    let kinds = read_kinds(&mut input, packing)?;
    let mut input = input.0;
    let has_descriptions = kinds.iter().copied().any(has_description);
    // Without descriptions, nothing is read.
    let mut coder = AnsDecoder::new(input, usize::from(has_descriptions));
    let numberings = read_numberings(&mut coder, kinds, limit, samples)?;
    if has_descriptions {
        input = coder.finish_run()?;
    }
    let changes = Changes {
        packing,
        unused_bits,
        numberings,
    };
    out.resize(samples * packing.moment_bytes(), 0);
    for pair in &changes.pairs() {
        let mut averages = vec![Averages::default(); pair.len()];
        let mut corrections = changes.corrections(pair);
        let mut windows = Windows::new(pair.len(), stored::PADDING, stored::PART);
        for part in out.chunks_mut(stored::PART * packing.moment_bytes()) {
            windows.advance_empty(part.len() / packing.moment_bytes());
            let mut coder = simd::run(CodePart {
                coder: AnsDecoder::new(input, pair.len()),
                windows: &mut windows.channels,
                averages: &mut averages,
                limit: limit as i32,
                blocks: &[],
            })?;
            changes.undo(&mut coder, &mut corrections, pair, &windows, part);
            input = coder.finish_run()?;
        }
    }
    changes.copy_channels(out);
    input.is_empty().then_some(())
}

fn decode_adaptive(
    mut input: Input,
    out: &mut Vec<u8>,
    packing: Packing,
    samples: usize,
) -> Option<()> {
    let (unused_bits, limit) = read_unused_bits(&mut input, packing)?;
    let mut settings = Adaptive {
        solvers: Vec::new(),
        filters: Vec::new(),
    };
    let count = usize::from(input.byte()?);
    for _ in 0..count.min(Adaptive::MAX_SOLVERS + 1) {
        settings.solvers.push(Solver {
            samples: input.byte()?,
            block: input.byte()?,
            memory: input.byte()?,
        });
    }
    let count = usize::from(input.byte()?);
    for _ in 0..count.min(Adaptive::MAX_FILTERS + 1) {
        settings.filters.push(Filter {
            taps: input.u16()?,
            other_taps: input.u16()?,
            rate: input.u16()?,
        });
    }
    let kinds = read_kinds(&mut input, packing)?;
    if !settings.is_valid() {
        return None;
    }

    let mut coder = RangeDecoder::new(input.0);
    let changes = Changes {
        packing,
        unused_bits,
        numberings: read_numberings(&mut coder, kinds, limit, samples)?,
    };
    out.resize(samples * packing.moment_bytes(), 0);
    for pair in &changes.pairs() {
        let mut states = adaptive::states(&settings, pair.len());
        let mut corrections = changes.corrections(pair);
        let mut windows = Windows::new(pair.len(), adaptive::PADDING, adaptive::WINDOW);
        for part in out.chunks_mut(adaptive::WINDOW * packing.moment_bytes()) {
            windows.advance_empty(part.len() / packing.moment_bytes());
            simd::run(CodeWindows {
                coder: &mut coder,
                windows: &mut windows.channels,
                states: &mut states,
                limit,
            });
            changes.undo(&mut coder, &mut corrections, pair, &windows, part);
            // A tiny invalid frame could otherwise claim a lot of audio, which takes long to decode.
            if coder.is_exhausted() {
                return None;
            }
        }
    }
    changes.copy_channels(out);
    coder.finish()
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        self.0.split_off(..count)
    }

    fn byte(&mut self) -> Option<u8> {
        self.0.split_off_first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use adaptive::WINDOW;
    use crab_test_signals::Noise;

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
        let windows = [
            (WINDOW, Settings::normal()),
            (stored::PART, Settings::fast()),
            (stored::SMALLEST_BLOCK, Settings::fast()),
        ];
        for (window, settings) in windows {
            every_length_works(window, &settings);
        }
    }

    fn every_length_works(window: usize, settings: &Settings) {
        let samples: Vec<_> = (0..2 * window as i32 + 100).map(|i| i * i % 1000).collect();
        for length in [1, 16, 63, 65, window - 1, window, window + 1, 2 * window] {
            for channels in [1, 2, 3] {
                let channels: Vec<_> = (0..channels).map(|i| &samples[i..i + length]).collect();
                let frame = encode(&channels, 16, settings);
                let decoded = decode(&frame, channels.len(), length, 16).unwrap();
                assert!(decoded == channels);
            }
        }
    }

    #[test]
    fn every_kind_of_frame_comes_back() {
        let mut noise = Noise::new(1);
        let loud: Vec<_> = (0..500).map(|_| noise.sample(16)).collect();
        let shifted: Vec<_> = loud.iter().map(|sample| sample >> 8 << 4).collect();
        let sparse: Vec<_> = loud.iter().map(|sample| (sample >> 10) * 3).collect();
        let frames = [
            (vec![5; 500], CONSTANT),
            (loud, VERBATIM),
            (shifted, STORED),
            (sparse, STORED),
        ];
        for (samples, kind) in frames {
            let frame = encode(&[&samples], 16, &Settings::fast());
            assert_eq!(frame[0], kind);
            assert!(decode(&frame, 1, 500, 16).unwrap() == [samples]);
        }
    }

    /// Audio with peaks that were cut off, amplified in a way that is only almost known.
    fn amplified(bits: u32, samples: usize) -> Vec<i32> {
        let mut noise = Noise::new(5);
        let limit = 1 << (bits - 1);
        let amplify = |i| {
            let number = noise.sample(bits - 1 - 3 * (i / 64 % 4) as u32);
            let sample = (f64::from(number) * 2.818_382_931).round() as i32;
            (sample + i32::from(i % 97 == 0)).clamp(-limit, limit - 1)
        };
        (0..samples).map(amplify).collect()
    }

    #[test]
    fn amplification_is_undone() {
        for (bits, length) in [(20, stored::PART + 5_000), (24, 2 * WINDOW + 900)] {
            let samples = amplified(bits, length);
            let shifted: Vec<_> = samples.iter().map(|sample| sample >> 3 << 3).collect();
            let quiet: Vec<_> = samples.iter().map(|sample| sample / 500).collect();
            for settings in [Settings::fast(), Settings::normal()] {
                let channels: [&[i32]; 3] = [&quiet, &samples, &samples];
                let frame = encode(&channels, bits, &settings);
                assert!(frame.len() < length * 3 * bits as usize / 8);
                assert!(decode(&frame, 3, length, bits).unwrap() == channels);
                if frame[0] == STORED {
                    assert_eq!(frame[2..5], [DENSE, AMPLIFIED, COPIED]);
                }
                let frame = encode(&[&shifted], bits, &settings);
                assert!(decode(&frame, 1, length, bits).unwrap() == [&shifted[..]]);
            }
        }
    }

    /// Damaged frames usually fail their checksum, but the decoder must not depend on that.
    #[test]
    fn damaged_frames_never_panic() {
        let mut noise = Noise::new(1);
        let dense: Vec<_> = (0..500).map(|_| noise.sample(13)).collect();
        let sparse: Vec<_> = dense.iter().map(|sample| (sample >> 6) * 3).collect();
        for (other, settings) in [
            (&dense, Settings::fast()),
            (&sparse, Settings::fast()),
            (&dense, Settings::normal()),
            (&sparse, Settings::normal()),
        ] {
            let frame = encode(&[&sparse, other], 16, &settings);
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
        for settings in [Settings::fast(), Settings::normal()] {
            let samples = amplified(24, 3_000);
            let frame = encode(&[&samples], 24, &settings);
            for at in (0..60).chain((60..frame.len()).step_by(199)) {
                for flip in [0x01, 0x80, 0xFF] {
                    let mut damaged = frame.clone();
                    damaged[at] ^= flip;
                    decode(&damaged, 1, 3_000, 24);
                }
            }
        }
    }

    #[test]
    fn frames_end_where_their_audio_does() {
        let mut noise = Noise::new(1);
        let loud: Vec<_> = (0..5_000).map(|_| noise.sample(16)).collect();
        let quiet: Vec<_> = loud.iter().map(|sample| sample >> 8).collect();
        for (samples, settings, kind) in [
            (&loud, Settings::fast(), VERBATIM),
            (&vec![5; 5_000], Settings::fast(), CONSTANT),
            (&quiet, Settings::fast(), STORED),
            (&quiet, Settings::normal(), ADAPTIVE),
        ] {
            let frame = encode(&[samples], 16, &settings);
            assert_eq!(frame[0], kind);
            assert!(decode(&frame, 1, 5_000, 16).is_some());
            // The range decoder reads 4 to 7 bytes that the encoder leaves out, and allows 8.
            let longer = [&frame[..], &[0; 8]].concat();
            assert!(decode(&longer, 1, 5_000, 16).is_none());
            let shorter = &frame[..frame.len().saturating_sub(5)];
            assert!(decode(shorter, 1, 5_000, 16).is_none());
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
        let mut noise = Noise::new(1);
        for bits in [8, 16, 20, 24] {
            let left: Vec<_> = (0..20_000)
                .map(|i| noise.sample(1 + i / 2_000 % (bits - 1)))
                .collect();
            let right: Vec<_> = left.iter().map(|s| s / 2 + noise.sample(4)).collect();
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
        let samples = amplified(24, 20_000);
        for settings in [Settings::fast(), Settings::normal()] {
            let encode = || encode(&[&samples], 24, &settings);
            assert!(simd::with_plain_version(encode) == encode());
        }
    }
}
