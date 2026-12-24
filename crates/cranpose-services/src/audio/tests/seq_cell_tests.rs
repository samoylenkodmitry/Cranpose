use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

#[test]
fn a_finished_write_reads_back() {
    let cell = SeqCell::new([1, 2, 3]);
    assert_eq!(cell.read(), Some([1, 2, 3]));
    assert!(cell.write([4, 5, 6]));
    assert_eq!(cell.read(), Some([4, 5, 6]));
}

#[test]
fn a_write_that_overlaps_another_loses_and_changes_nothing() {
    let cell = SeqCell::new([7, 7]);
    // Starts a write by hand and leaves it unfinished, as a writer on another thread would
    cell.sequence.store(1, Ordering::Relaxed);
    assert!(!cell.write([8, 8]));
    assert_eq!(cell.read(), None, "a read during a write is refused");
    cell.sequence.store(2, Ordering::Release);
    assert_eq!(cell.read(), Some([7, 7]));
}

// A reader on another thread sees the words of one write or the words of the one before, and
// never a mix of two: each write puts one value in every word. The writer goes on until the reader
// has read many of its writes. Each gives up its core at times, so a busy machine runs the other.
#[test]
fn a_reader_never_sees_a_mix_of_two_writes() {
    const WRITES_READ: u32 = 10_000;
    let cell = SeqCell::new([0; 8]);
    let done = AtomicBool::new(false);
    let last = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut value = 0_u32;
            while !done.load(Ordering::Acquire) {
                value = value.wrapping_add(1);
                assert!(cell.write([value; 8]), "the only writer lost a write");
                if value.is_multiple_of(64) {
                    std::thread::yield_now();
                }
            }
            value
        });
        let mut seen = 0;
        let mut latest = 0;
        let mut torn = None;
        while seen < WRITES_READ && torn.is_none() {
            if let Some(words) = cell.read() {
                torn = words.iter().any(|word| *word != words[0]).then_some(words);
                if words[0] == latest {
                    std::thread::yield_now();
                } else {
                    seen += 1;
                    latest = words[0];
                }
            }
        }
        // The writer ends before a failure is told, or the scope would wait for it.
        done.store(true, Ordering::Release);
        assert_eq!(torn, None, "a read mixed the words of two writes");
        writer.join().expect("the writer ends")
    });
    assert_eq!(cell.read(), Some([last; 8]));
}
