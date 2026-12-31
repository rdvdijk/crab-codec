//! Choosing how to change the samples of a frame, by comparing the sizes.

use crate::amplified::{self, Found};
use crate::changes::{Changes, Numbering, limit};
use crate::frame::encode;
use crate::packed::Packing;
use crate::settings::{Adaptive, Settings};
use crate::sparse::UsedValues;

/// Finds the changes that most likely give the smallest frame.
pub fn find_changes(data: &[u8], packing: Packing, settings: &Settings) -> Changes {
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
        return unchanged;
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
    candidates.swap_remove(best)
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
