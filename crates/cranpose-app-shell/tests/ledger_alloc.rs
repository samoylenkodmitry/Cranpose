//! The global allocator of the steady-frame ledger's benches: the bytes a
//! phase's reallocs keep.

#[path = "../benches/support/ledger_alloc.rs"]
mod ledger_alloc;

use std::hint::black_box;

use ledger_alloc::{LEDGER, LedgerRegion};

#[test]
fn a_realloc_keeps_the_smaller_of_its_old_and_new_size() {
    let mut bytes = black_box(Vec::<u8>::with_capacity(100));
    let region = LedgerRegion::new();
    // 100 bytes to 40 keeps 40; 40 to 960 keeps 40.
    bytes.shrink_to(40);
    bytes.reserve_exact(960);
    let calls = region.change();
    black_box(&bytes);
    assert_eq!(calls.stats.reallocations, 2);
    assert_eq!(calls.realloc_kept, 80);
    assert!(LEDGER.stats().reallocations >= calls.stats.reallocations);
}
