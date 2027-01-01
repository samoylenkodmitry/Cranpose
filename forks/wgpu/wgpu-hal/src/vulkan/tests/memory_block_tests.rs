use alloc::vec::Vec;
use core::ops::Range;

use super::{next_block_size, TakenRanges};

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;

fn ranges(block: &TakenRanges) -> Vec<Range<u64>> {
    block.iter().map(|(_, range)| range).collect()
}

#[test]
fn a_resource_starts_at_its_alignment() {
    let mut block = TakenRanges::new(MB);
    assert_eq!(block.take(100, 4, "a"), Some(0));
    assert_eq!(block.take(100, 256, "b"), Some(256));
    assert_eq!(block.take(100, 4, "c"), Some(100), "the gap before b holds c");
}

#[test]
fn a_block_holds_exactly_its_size() {
    let mut block = TakenRanges::new(MB);
    assert_eq!(block.take(MB + 1, 1, "too large"), None);
    assert_eq!(block.take(MB, 64 * KB, "whole"), Some(0));
    assert_eq!(block.take(1, 1, "one byte more"), None);
    block.give_back(0);
    assert!(block.is_empty());
    assert_eq!(block.take(MB, 64 * KB, "whole again"), Some(0));
}

#[test]
fn neighbours_given_back_make_one_gap() {
    let mut block = TakenRanges::new(4 * KB);
    for index in 0..4 {
        assert_eq!(block.take(KB, KB, "part"), Some(index * KB));
    }
    block.give_back(KB);
    assert_eq!(block.take(2 * KB, KB, "two parts"), None);
    block.give_back(2 * KB);
    assert_eq!(block.take(2 * KB, KB, "two parts"), Some(KB));
}

#[test]
fn sizes_and_alignments_near_the_largest_offset_do_not_overflow() {
    let mut block = TakenRanges::new(u64::MAX);
    assert_eq!(block.take(1, 1, "first"), Some(0));
    assert_eq!(block.take(u64::MAX - 1, 1 << 63, "no room"), None);
    assert_eq!(block.take(1, 1 << 63, "far"), Some(1 << 63));
    assert_eq!(block.take(1, 1 << 63, "past the end"), None);
}

#[test]
fn resources_that_come_and_go_never_share_a_byte() {
    let mut block = TakenRanges::new(MB);
    let mut live: Vec<Range<u64>> = Vec::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = move |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    for _ in 0..20_000 {
        if live.is_empty() || random(100) < 55 {
            let size = 1 + random(40 * KB);
            let alignment = 1 << random(13);
            let held: u64 = live.iter().map(|range| range.end - range.start).sum();
            match block.take(size, alignment, "resource") {
                Some(offset) => {
                    assert_eq!(offset % alignment, 0);
                    assert!(offset + size <= MB);
                    assert!(live
                        .iter()
                        .all(|range| offset + size <= range.start || range.end <= offset));
                    live.push(offset..offset + size);
                }
                None => assert!(held > 0, "an empty block holds a small resource"),
            }
        } else {
            let gone = live.swap_remove(random(live.len() as u64) as usize);
            block.give_back(gone.start);
        }
    }
    live.sort_by_key(|range| range.start);
    assert_eq!(ranges(&block), live);
    for range in live {
        block.give_back(range.start);
    }
    assert_eq!(block.take(MB, 1, "whole"), Some(0), "every byte came back");
}

#[test]
fn blocks_grow_with_what_they_hold() {
    let sizes = MB..4 * MB;
    assert_eq!(next_block_size(0, &sizes), MB);
    assert_eq!(next_block_size(16 * MB, &sizes), MB);
    assert_eq!(next_block_size(17 * MB, &sizes), 2 * MB);
    assert_eq!(next_block_size(33 * MB, &sizes), 4 * MB);
    assert_eq!(next_block_size(400 * MB, &sizes), 4 * MB);
    assert_eq!(next_block_size(u64::MAX, &sizes), 4 * MB);
}
