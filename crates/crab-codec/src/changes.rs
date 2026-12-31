//! Changes that make the samples of a frame smaller before they are predicted.

use crate::amplified::{Amplifier, Corrections, Gain};
use crate::coder::{Coder, RangeEncoder};
use crate::packed::Packing;
use crate::sparse::UsedValues;

/// Kinds of channels in a compressed frame.
pub const DENSE: u8 = 0;
/// Renumbered with [`UsedValues`].
pub const SPARSE: u8 = 1;
/// Divided by a [`Gain`].
pub const AMPLIFIED: u8 = 2;
/// The same as the channel before it, so nothing else is stored.
pub const COPIED: u8 = 3;

/// How the samples of a channel were made smaller before they were predicted.
pub enum Numbering {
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
pub struct Changes {
    pub packing: Packing,
    pub unused_bits: u32,
    /// For each channel.
    pub numberings: Vec<Numbering>,
}

impl Changes {
    pub fn kinds(&self) -> impl Iterator<Item = u8> {
        self.numberings.iter().map(Numbering::kind)
    }

    pub fn is_described(&self) -> bool {
        self.kinds().any(has_description)
    }

    /// The number of bytes that describe the changes in a frame.
    pub fn description_size(&self, samples: usize) -> usize {
        let mut coder = RangeEncoder::new(Vec::new());
        self.write_numberings(&mut coder, samples);
        coder.finish().len()
    }

    pub fn write_numberings(&self, coder: &mut impl Coder, samples: usize) {
        for numbering in &self.numberings {
            numbering.write(coder, self.limit(), samples);
        }
    }

    pub fn limit(&self) -> i64 {
        limit(self.packing, self.unused_bits)
    }

    /// Channels that are predicted from each other. The last one may be alone.
    pub fn pairs(&self) -> Vec<Vec<usize>> {
        let is_coded = |&channel: &usize| !matches!(self.numberings[channel], Numbering::Copied);
        let coded: Vec<_> = (0..self.numberings.len()).filter(is_coded).collect();
        coded.chunks(2).map(Vec::from).collect()
    }

    /// Fills in the channels that are the same as the one before.
    pub fn copy_channels(&self, out: &mut [u8]) {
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
    pub fn corrections(&self, pair: &[usize]) -> Vec<Option<(Amplifier, Corrections)>> {
        let corrections = |numbering: &Numbering| match numbering {
            Numbering::Amplified(gain) => Some((gain.amplifier(self.limit()), Corrections::new())),
            _ => None,
        };
        pair.iter()
            .map(|&i| corrections(&self.numberings[i]))
            .collect()
    }

    /// Codes where the samples that start `data` differ from the amplified numbers in `windows`.
    pub fn write_corrections(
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

    /// Changes the samples that start `data`, and adds them to windows without new samples.
    pub fn apply(&self, pair: &[usize], data: &[u8], windows: &mut Windows) {
        for (channel, window) in pair.iter().copied().zip(&mut windows.channels) {
            let samples = self.packing.channel(data, channel).take(windows.length);
            let samples = samples.map(|sample| sample >> self.unused_bits);
            match &self.numberings[channel] {
                Numbering::Dense | Numbering::Copied => window.extend(samples),
                Numbering::Sparse(used) => window.extend(samples.map(|s| used.number(s))),
                Numbering::Amplified(gain) => {
                    let amplifier = gain.amplifier(self.limit());
                    window.extend(samples.map(|sample| amplifier.number(sample)));
                }
            }
        }
    }

    /// Undoes the changes and packs the samples of a pair into `out`.
    pub fn undo(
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

/// Samples without their unused bits are in `-limit..limit`.
pub fn limit(packing: Packing, unused_bits: u32) -> i64 {
    1 << (packing.bits - unused_bits - 1)
}

/// Whether more about a channel is stored before the samples.
pub fn has_description(kind: u8) -> bool {
    matches!(kind, SPARSE | AMPLIFIED)
}

/// Reads what [`Changes::write_numberings`] wrote. Returns `None` if the input is invalid.
pub fn read_numberings(
    coder: &mut impl Coder,
    kinds: &[u8],
    limit: i64,
    samples: usize,
) -> Option<Vec<Numbering>> {
    let read = |&kind| Numbering::read(coder, kind, limit, samples);
    kinds.iter().map(read).collect()
}

/// A part of one or two channels: the `padding` samples before it, then at most `length` new ones.
pub struct Windows {
    pub channels: Vec<Vec<i32>>,
    padding: usize,
    length: usize,
}

impl Windows {
    pub fn new(channels: usize, padding: usize, length: usize) -> Self {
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
    pub fn advance(&mut self) {
        for window in &mut self.channels {
            window.drain(..window.len() - self.padding);
        }
    }

    /// Makes room for new samples, and adds zeros in their place.
    pub fn advance_empty(&mut self, samples: usize) {
        self.advance();
        for window in &mut self.channels {
            window.resize(self.padding + samples, 0);
        }
    }
}
