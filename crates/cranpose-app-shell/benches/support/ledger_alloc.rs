use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering},
};

use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};

// The global allocator of a bench that the steady-frame ledger
// (scripts/perf/steady_ledger.sh) counts: stats_alloc's counts, and the bytes
// each `realloc` keeps, the smaller of its old and new size, which it copies
// when it moves the block.
pub(crate) struct LedgerAlloc {
    stats: &'static StatsAlloc<System>,
    kept: AtomicUsize,
}

#[global_allocator]
pub(crate) static LEDGER: LedgerAlloc = LedgerAlloc {
    stats: &INSTRUMENTED_SYSTEM,
    kept: AtomicUsize::new(0),
};

impl LedgerAlloc {
    // The counts since the process started.
    pub(crate) fn stats(&self) -> Stats {
        self.stats.stats()
    }
}

#[expect(
    unsafe_code,
    reason = "a global allocator implements GlobalAlloc, an unsafe trait"
)]
// SAFETY: every call passes its caller's arguments, under the same contract,
// to stats_alloc's allocator.
unsafe impl GlobalAlloc for LedgerAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller keeps GlobalAlloc::alloc's contract.
        unsafe { self.stats.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller keeps GlobalAlloc::alloc_zeroed's contract.
        unsafe { self.stats.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller keeps GlobalAlloc::dealloc's contract.
        unsafe { self.stats.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        self.kept
            .fetch_add(layout.size().min(new_size), Ordering::Relaxed);
        // SAFETY: the caller keeps GlobalAlloc::realloc's contract.
        unsafe { self.stats.realloc(ptr, layout, new_size) }
    }
}

// The allocator calls of a phase, from its start.
pub(crate) struct LedgerRegion {
    region: Region<'static, System>,
    kept: usize,
}

// A phase's allocator calls, and the bytes its reallocs kept.
pub(crate) struct PhaseCalls {
    pub(crate) stats: Stats,
    pub(crate) realloc_kept: usize,
}

impl LedgerRegion {
    pub(crate) fn new() -> Self {
        Self {
            region: Region::new(LEDGER.stats),
            kept: LEDGER.kept.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn change(&self) -> PhaseCalls {
        PhaseCalls {
            stats: self.region.change(),
            realloc_kept: LEDGER.kept.load(Ordering::Relaxed) - self.kept,
        }
    }
}
