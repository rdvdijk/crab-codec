/// A predictor that keeps solving which mix of recent samples would have predicted best.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Solver {
    /// Number of past samples of the channel itself: 8, 16 or 32. If the channel is part of a pair,
    /// half as many samples of the other channel are added.
    pub samples: u8,
    /// Number of samples after which it solves again: 16, 32, 64 or 128.
    pub block: u8,
    /// With each new block, older blocks lose a 1/2^`memory` part of their weight. Must be at least
    /// 1. `block * 2^memory` can be at most 16,384.
    pub memory: u8,
}

/// One adaptive filter of the cascade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Filter {
    /// Number of past values the filter looks at. Must be a multiple of 16 and not 0.
    pub taps: u16,
    /// Number of past values of the other channel, if the channel is part of a pair. Must be a
    /// multiple of 16.
    pub other_taps: u16,
    /// Learning rate in units of 1/65536.
    pub rate: u16,
}

/// How frames are coded. The decoder reads it from each frame.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Settings {
    /// The encoder calculates coefficients for the predictions and stores them. Fast to decode.
    Stored,
    /// The encoder and the decoder both keep learning how to predict. Smaller, but slower.
    Adaptive(Adaptive),
}

/// Predictors that learn from the audio that they already know.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Adaptive {
    /// 1 to 4. Their predictions are averaged, with more weight for those that did well lately.
    pub solvers: Vec<Solver>,
    /// At most 8, with at most 4,096 taps for both channels of a pair in total. Each one predicts
    /// what the solvers and the filters before it left over, so the longest usually comes first.
    /// Decoding takes about as long as encoding, and longer filters slow down both.
    pub filters: Vec<Filter>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::normal()
    }
}

impl Settings {
    /// Files are about 3% larger than with [`Settings::normal`]. Encoding is about 3 times as fast,
    /// and decoding about 6 times.
    #[must_use]
    pub fn fast() -> Self {
        Self::Stored
    }

    /// The default.
    #[must_use]
    pub fn normal() -> Self {
        Self::new(
            &[(16, 128, 4), (8, 128, 2)],
            &[(512, 128, 5500), (256, 32, 5500), (16, 0, 2949)],
        )
    }

    /// Files are about 0.3% smaller than with [`Settings::normal`], in about twice the time.
    #[must_use]
    pub fn max() -> Self {
        Self::new(
            &[(32, 128, 6), (16, 128, 4), (16, 128, 2), (8, 32, 2)],
            &[
                (1024, 256, 3671),
                (512, 32, 3671),
                (256, 32, 5506),
                (32, 16, 4128),
                (16, 0, 4128),
            ],
        )
    }

    fn new(solvers: &[(u8, u8, u8)], filters: &[(u16, u16, u16)]) -> Self {
        let solver = |&(samples, block, memory)| Solver::new(samples, block, memory);
        let filter = |&(taps, other_taps, rate)| Filter::new(taps, other_taps, rate);
        Self::Adaptive(Adaptive::new(
            solvers.iter().map(solver).collect(),
            filters.iter().map(filter).collect(),
        ))
    }

    /// The name of the preset with these settings: `fast`, `normal` or `max`. `custom` for others.
    #[must_use]
    pub fn name(&self) -> &'static str {
        let presets = [
            ("fast", Self::fast()),
            ("normal", Self::normal()),
            ("max", Self::max()),
        ];
        let preset = presets.iter().find(|(_, settings)| settings == self);
        preset.map_or("custom", |(name, _)| name)
    }

    /// The longest filters need the most time to learn. Longer frames also use more memory.
    pub(crate) fn frame_seconds(&self) -> u32 {
        match self {
            Self::Adaptive(adaptive)
                if adaptive.filters.iter().any(|filter| filter.taps >= 1024) =>
            {
                4
            }
            _ => 2,
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        match self {
            Self::Stored => true,
            Self::Adaptive(adaptive) => adaptive.is_valid(),
        }
    }
}

impl Adaptive {
    /// The [`Encoder`](crate::Encoder) refuses settings that are out of range.
    #[must_use]
    pub fn new(solvers: Vec<Solver>, filters: Vec<Filter>) -> Self {
        Self { solvers, filters }
    }

    pub(crate) const MAX_SOLVERS: usize = 4;
    pub(crate) const MAX_FILTERS: usize = 8;
    /// Of all filters together, to limit the time that a frame can take.
    pub(crate) const MAX_TAPS: u32 = 4096;

    pub(crate) fn is_valid(&self) -> bool {
        let taps = self.filters.iter();
        let taps: u32 = taps
            .map(|filter| u32::from(filter.taps) + u32::from(filter.other_taps))
            .sum();
        (1..=Self::MAX_SOLVERS).contains(&self.solvers.len())
            && self.solvers.iter().all(Solver::is_valid)
            && self.filters.len() <= Self::MAX_FILTERS
            && taps <= Self::MAX_TAPS
            && self.filters.iter().all(|filter| {
                filter.taps > 0
                    && filter.taps.is_multiple_of(16)
                    && filter.other_taps.is_multiple_of(16)
            })
    }
}

impl Solver {
    /// See the fields for the values that are allowed.
    #[must_use]
    pub fn new(samples: u8, block: u8, memory: u8) -> Self {
        Self {
            samples,
            block,
            memory,
        }
    }

    fn is_valid(&self) -> bool {
        matches!(self.samples, 8 | 16 | 32)
            && matches!(self.block, 16 | 32 | 64 | 128)
            && self.memory > 0
            && u32::from(self.memory) + self.block.ilog2() <= 14
    }
}

impl Filter {
    /// See the fields for the values that are allowed.
    #[must_use]
    pub fn new(taps: u16, other_taps: u16, rate: u16) -> Self {
        Self {
            taps,
            other_taps,
            rate,
        }
    }
}
