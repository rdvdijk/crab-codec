//! Renumbering for channels that skip many sample values.
//!
//! Audio that was amplified after it was reduced to 16 bits, for example, never uses some values.
//! Numbering only the used values makes the prediction errors smaller.

use crate::coder::Coder;
use crate::fit::log2;
use crate::probability::Probability;

/// The number of previous values whose use predicts the use of the next one.
const HISTORY_BITS: u32 = 12;

/// The sample values that a channel uses, in ascending order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsedValues {
    values: Vec<i32>,
    /// How many of the values are negative.
    negative: usize,
}

impl UsedValues {
    /// The lowest and highest sample, and the number of samples. In a range that is wider than that
    /// number, values are also skipped by chance.
    fn range(samples: impl Iterator<Item = i32>) -> Option<(i32, i32, usize)> {
        let (mut min, mut max, mut count) = (i32::MAX, i32::MIN, 0);
        for sample in samples {
            (min, max) = (min.min(sample), max.max(sample));
            count += 1;
        }
        (count > 0 && ((max - min) as usize) < count).then_some((min, max, count))
    }

    /// Finds the used values, if skipping the others is likely to be worthwhile. Also gives how many
    /// bits smaller that makes the usual samples.
    pub fn find(samples: impl Iterator<Item = i32> + Clone) -> Option<(Self, f64)> {
        let (min, max, count) = Self::range(samples.clone())?;
        let mut used = vec![false; (max - min) as usize + 1];
        let mut total = 0;
        for sample in samples {
            used[(sample - min) as usize] = true;
            total += u64::from(sample.unsigned_abs());
        }
        // Loud values are rare, so only the usual ones say something about the source.
        let usual = (total / count as u64) as i32;
        let from = (-usual).clamp(min, max) - min;
        let to = usual.clamp(min, max) - min;
        let center = &used[from as usize..=to as usize];
        let used_count = center.iter().filter(|&&used| used).count();
        if used_count * 20 >= center.len() * 19 {
            return None;
        }
        let saved = log2(center.len() as f64) - log2(used_count.max(1) as f64);
        let values = (min..=max).zip(used).filter(|&(_, used)| used);
        let values = Self::new(values.map(|(value, _)| value).collect());
        Some((values, saved))
    }

    fn new(values: Vec<i32>) -> Self {
        let negative = values.partition_point(|&value| value < 0);
        Self { values, negative }
    }

    /// The number of a used value. Numbers have the same sign as their value or are 0.
    pub fn number(&self, value: i32) -> i32 {
        self.values.partition_point(|&used| used < value) as i32 - self.negative as i32
    }

    /// The value with a number. Damaged input can have numbers without a value.
    pub fn value(&self, number: i32) -> i32 {
        let index = i64::from(number) + self.negative as i64;
        self.values[index.clamp(0, self.values.len() as i64 - 1) as usize]
    }

    /// Codes the set. The decoder passes `None`, and gets `None` back if the input is invalid.
    ///
    /// `count` samples in `-limit..limit` use the set. Its range is not wider than that, which keeps
    /// small invalid frames from causing much work.
    pub fn code(
        coder: &mut impl Coder,
        known: Option<&Self>,
        limit: i64,
        count: usize,
    ) -> Option<Self> {
        let known = known.map_or(&[][..], |known| &known.values);
        let first = known.first().map_or(0, |&value| i64::from(value) + limit);
        let last = known.last().map_or(0, |&value| i64::from(value) + limit);
        let first = i64::from(coder.raw(first as u32, 24)) - limit;
        let last = i64::from(coder.raw(last as u32, 24)) - limit;
        if last >= limit || first > last || last - first >= count as i64 {
            return None;
        }

        let mut models = vec![Probability::EVEN; 1 << HISTORY_BITS];
        let mut history = 0;
        let mut remaining = known.iter().peekable();
        let mut values = Vec::new();
        for value in first as i32..=last as i32 {
            let used = remaining.next_if_eq(&&value).is_some();
            let used = models[history].code(coder, used);
            history = (history << 1 | usize::from(used)) & (models.len() - 1);
            if used {
                values.push(value);
            }
        }
        (!values.is_empty()).then(|| Self::new(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::{RangeDecoder, RangeEncoder};

    fn amplified(numerator: i32, denominator: i32) -> Vec<i32> {
        (0..200_000)
            .map(|i: i32| (i * 7_919 % 20_001 - 10_000) * numerator / denominator)
            .collect()
    }

    #[test]
    fn regular_gaps_are_cheap_to_describe() {
        for (numerator, denominator) in [(3, 1), (3, 2), (137, 100)] {
            let samples = amplified(numerator, denominator);
            let used = UsedValues::find(samples.iter().copied()).unwrap().0;
            let mut encoder = RangeEncoder::new(Vec::new());
            UsedValues::code(&mut encoder, Some(&used), 1 << 15, samples.len());
            let bytes = encoder.finish();
            assert!(
                bytes.len() < 400,
                "{numerator}/{denominator}: {}",
                bytes.len()
            );
            let decoded =
                UsedValues::code(&mut RangeDecoder::new(&bytes), None, 1 << 15, samples.len());
            assert_eq!(decoded.as_ref(), Some(&used));
            for sample in samples {
                let number = used.number(sample);
                assert!(number.abs() <= sample.abs());
                assert_eq!(used.value(number), sample);
            }
        }
    }

    #[test]
    fn dense_values_are_left_alone() {
        assert_eq!(UsedValues::find(amplified(1, 1).into_iter()), None);
        assert_eq!(UsedValues::find(amplified(2, 3).into_iter()), None);
    }
}
