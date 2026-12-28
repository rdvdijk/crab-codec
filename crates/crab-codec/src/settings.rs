/// One adaptive filter of the cascade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Number of past values the filter looks at. Must be a multiple of 16. All filters
    /// together can have 4,096.
    pub taps: u16,
    /// Learning rate in units of 1/65536.
    pub rate: u16,
}

/// The settings that a frame is coded with. The decoder reads them from the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// At most 8. Each one predicts what the filters before it left over, so the longest usually
    /// comes first. Decoding takes about as long as encoding, and longer filters slow down both.
    pub filters: Vec<Filter>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::normal()
    }
}

impl Settings {
    pub(crate) const MAX_FILTERS: usize = 8;
    /// Of all filters together, to limit the time that a frame can take.
    pub(crate) const MAX_TAPS: u32 = 4096;

    /// Files are about 1% larger than with [`Settings::normal`], in about 20% less time.
    pub fn fast() -> Self {
        Self::new(&[(32, 2949), (16, 2949)])
    }

    /// The default.
    pub fn normal() -> Self {
        Self::new(&[(256, 3933), (32, 2949), (16, 2949)])
    }

    /// Files are about 0.4% smaller than with [`Settings::normal`], in about 1.7 times the time.
    pub fn max() -> Self {
        Self::new(&[(1024, 2622), (256, 3933), (32, 2949), (16, 2949)])
    }

    fn new(filters: &[(u16, u16)]) -> Self {
        Self {
            filters: filters
                .iter()
                .map(|&(taps, rate)| Filter { taps, rate })
                .collect(),
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        let taps: u32 = self
            .filters
            .iter()
            .map(|filter| u32::from(filter.taps))
            .sum();
        self.filters.len() <= Self::MAX_FILTERS
            && taps <= Self::MAX_TAPS
            && self
                .filters
                .iter()
                .all(|filter| filter.taps > 0 && filter.taps.is_multiple_of(16))
    }
}
