/// One adaptive filter of the cascade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Number of past values the filter looks at. Must be a multiple of 16.
    pub taps: u16,
    /// Learning rate in units of 1/65536.
    pub rate: u16,
}

/// The settings that a frame is coded with. The decoder reads them from the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub filters: Vec<Filter>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::normal()
    }
}

impl Settings {
    pub(crate) const MAX_FILTERS: usize = 8;
    pub(crate) const MAX_TAPS: u16 = 4096;

    pub fn fast() -> Self {
        Self::new(&[(32, 983), (16, 983)])
    }

    pub fn normal() -> Self {
        Self::new(&[(256, 1311), (32, 983), (16, 983)])
    }

    pub fn max() -> Self {
        Self::new(&[(1024, 1311), (256, 1311), (32, 983), (16, 983)])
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
        self.filters.len() <= Self::MAX_FILTERS
            && self.filters.iter().all(|filter| {
                filter.taps > 0 && filter.taps <= Self::MAX_TAPS && filter.taps.is_multiple_of(16)
            })
    }
}
