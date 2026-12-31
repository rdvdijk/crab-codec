//! Measures the most memory in use while an input is processed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static HIGHEST: AtomicUsize = AtomicUsize::new(0);

/// An allocation above this fails, which stops the process.
const HARD_LIMIT: usize = 2 << 30;

pub struct Measured;

// SAFETY: this only counts, and leaves the work to the system allocator.
unsafe impl GlobalAlloc for Measured {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let in_use = IN_USE.fetch_add(layout.size(), Relaxed) + layout.size();
        HIGHEST.fetch_max(in_use, Relaxed);
        if in_use > HARD_LIMIT {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller keeps the rules of `alloc`, which are the same here.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: `pointer` came from `System` with this layout, because `alloc` passes both on.
        unsafe { System.dealloc(pointer, layout) }
    }
}

/// Runs `work` and returns the most memory it had in use, in bytes.
pub fn measure(work: impl FnOnce()) -> usize {
    let before = IN_USE.load(Relaxed);
    HIGHEST.store(before, Relaxed);
    work();
    HIGHEST.load(Relaxed).saturating_sub(before)
}
