//! Finds out whether an input reached code that no earlier input did.

use std::slice;
use std::sync::Mutex;

/// The start and length of the counters of each compiled module. The compiler adds these if the
/// flags in `run.sh` are used. Without them there are no counters, and all input looks alike.
static COUNTERS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// # Safety
///
/// Only called by code that the compiler generates.
#[unsafe(no_mangle)]
unsafe extern "C" fn __sanitizer_cov_8bit_counters_init(start: *mut u8, end: *mut u8) {
    let counters = (start as usize, end as usize - start as usize);
    let mut all = COUNTERS.lock().unwrap();
    if counters.1 > 0 && !all.contains(&counters) {
        all.push(counters);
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
            seen: counters.iter().map(|&(_, size)| vec![0; size]).collect(),
        }
    }

    pub fn start(&self) {
        for counters in counters() {
            counters.fill(0);
        }
    }

    /// Whether anything new was reached since [`Coverage::start`].
    pub fn finish(&mut self) -> bool {
        let mut is_new = false;
        for (seen, counters) in self.seen.iter_mut().zip(counters()) {
            for (seen, &mut count) in seen.iter_mut().zip(counters) {
                let range = match count {
                    0 => continue,
                    1..=3 => 1 << (count - 1),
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

fn counters() -> impl Iterator<Item = &'static mut [u8]> {
    let all = COUNTERS.lock().unwrap().clone();
    all.into_iter().map(|(start, size)| {
        // SAFETY: the compiler reserved this memory for the whole run. Other threads may count at
        // the same time, which can only make a count wrong.
        unsafe { slice::from_raw_parts_mut(start as *mut u8, size) }
    })
}
