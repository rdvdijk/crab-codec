//! Finds out whether an input reached code that no earlier input did.

use std::slice;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// The counters of each compiled module. The compiler adds these if the
/// flags in `run.sh` are used. Without them there are no counters, and all input looks alike.
static COUNTERS: Mutex<Vec<&[AtomicU8]>> = Mutex::new(Vec::new());

/// # Safety
///
/// Only called by code that the compiler generates, with the start and end of memory that exists for
/// the whole run.
#[unsafe(no_mangle)]
unsafe extern "C" fn __sanitizer_cov_8bit_counters_init(start: *mut u8, end: *mut u8) {
    let size = end as usize - start as usize;
    let mut all = COUNTERS.lock().unwrap();
    if size > 0 && !all.iter().any(|known| known.as_ptr() == start.cast()) {
        // SAFETY: the compiler reserved this memory for the whole run, and an `AtomicU8` looks the
        // same as a `u8`. Being atomic, it may change while this reference exists.
        all.push(unsafe { slice::from_raw_parts(start.cast(), size) });
    }
}

pub struct Coverage {
    /// For each counter, a bit for every range of counts that was seen.
    seen: Vec<Vec<u8>>,
}

impl Coverage {
    pub fn new() -> Self {
        let counters = COUNTERS.lock().unwrap();
        Self {
            seen: counters
                .iter()
                .map(|counters| vec![0; counters.len()])
                .collect(),
        }
    }

    pub fn start(&self) {
        for counter in counters().iter().copied().flatten() {
            counter.store(0, Relaxed);
        }
    }

    /// Whether anything new was reached since [`Coverage::start`].
    pub fn finish(&mut self) -> bool {
        let mut is_new = false;
        for (seen, counters) in self.seen.iter_mut().zip(counters()) {
            for (seen, count) in seen.iter_mut().zip(counters) {
                let range = match count.load(Relaxed) {
                    0 => continue,
                    count @ 1..=3 => 1 << (count - 1),
                    4..=7 => 1 << 3,
                    8..=15 => 1 << 4,
                    16..=31 => 1 << 5,
                    32..=127 => 1 << 6,
                    _ => 1 << 7,
                };
                is_new |= *seen & range == 0;
                *seen |= range;
            }
        }
        is_new
    }

    /// The number of places in the code that were reached.
    pub fn places(&self) -> usize {
        self.seen
            .iter()
            .flatten()
            .filter(|&&seen| seen != 0)
            .count()
    }
}

fn counters() -> Vec<&'static [AtomicU8]> {
    COUNTERS.lock().unwrap().clone()
}
