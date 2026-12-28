use crate::coder::Coder;

/// The probability of a 1, learned quickly at first and more slowly later.
///
/// The highest 22 bits hold the probability and the lowest 10 count the updates.
#[derive(Clone, Copy)]
pub struct Probability(u32);

impl Probability {
    pub const EVEN: Self = Self(1 << 31);
    const COUNT_MASK: u32 = (1 << 10) - 1;
    const MAX_COUNT: usize = 250;

    #[inline(always)]
    pub fn code(&mut self, coder: &mut impl Coder, bit: bool) -> bool {
        let bit = coder.bit(bit, self.value() as u16);
        self.update(bit);
        bit
    }

    /// In units of 1/65536, and never close enough to certainty to make a surprise expensive.
    fn value(self) -> u32 {
        const MARGIN: u32 = 24;
        (self.0 >> 16).clamp(MARGIN, 65_536 - MARGIN)
    }

    #[inline(always)]
    fn update(&mut self, bit: bool) {
        const RATES: [u32; Probability::MAX_COUNT + 1] = {
            let mut rates = [0; Probability::MAX_COUNT + 1];
            let mut count = 0;
            while count < rates.len() {
                rates[count] = 65_536 * 10 / (count as u32 * 10 + 16);
                count += 1;
            }
            rates
        };
        let count = self.0 & Self::COUNT_MASK;
        let current = i64::from(self.0 >> 10);
        let target = if bit { (1 << 22) - 1 } else { 0 };
        let step = ((target - current) * i64::from(RATES[count as usize])) >> 16;
        let next = (current + step) as u32;
        self.0 = next << 10 | (count + 1).min(Self::MAX_COUNT as u32);
    }
}
