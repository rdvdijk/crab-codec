//! How the frames of a file are stored, for people who want to know more about it.

use crate::changes::Numbering;
use crate::settings::Settings;

/// How one frame is stored. See [`Decoder::frames`](crate::Decoder::frames).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FrameInfo {
    /// The position in the file of the first sample, counted per channel.
    pub position: u64,
    /// The number of samples per channel.
    pub samples: u32,
    /// The size in the file, including the frame header.
    pub bytes: u32,
    /// How the samples are coded.
    pub coding: FrameCoding,
    /// The number of lowest bits that are 0 in every sample, and are not stored.
    pub unused_bits: u32,
    /// What was changed in each channel before its samples were predicted. Empty for frames without
    /// predictions.
    pub changes: Vec<ChannelChange>,
}

/// How the samples of a frame are coded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameCoding {
    /// As they are, because nothing made them smaller.
    Verbatim,
    /// Every channel has one value in the whole frame, such as silence.
    Constant,
    /// As the differences from predictions.
    Predicted(Settings),
}

/// What was changed in a channel to make its samples smaller.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ChannelChange {
    /// Nothing.
    None,
    /// The samples use only some of the possible values, and those got new numbers.
    Renumbered,
    /// An earlier amplification was undone.
    Amplified {
        /// What the samples had been multiplied by.
        factor: f64,
    },
    /// The channel is the same as the one before it, so it is not stored.
    Copied,
}

impl ChannelChange {
    pub(crate) fn of(numbering: &Numbering) -> Self {
        match numbering {
            Numbering::Dense => Self::None,
            Numbering::Sparse(_) => Self::Renumbered,
            Numbering::Amplified(gain) => Self::Amplified {
                factor: gain.factor,
            },
            Numbering::Copied => Self::Copied,
        }
    }
}
