//! Which bytes of one block of device memory are taken.

use alloc::{boxed::Box, vec::Vec};
use core::ops::Range;

/// A range of a block and the name of the resource that holds it.
struct Taken {
    range: Range<u64>,
    name: Box<str>,
}

/// The taken ranges of a block in the order of their offsets. The free bytes
/// are the gaps between them, so a range given back joins its neighbours
/// without any work.
pub(super) struct TakenRanges {
    taken: Vec<Taken>,
    free: u64,
    end: u64,
}

impl TakenRanges {
    pub(super) const fn new(size: u64) -> Self {
        Self {
            taken: Vec::new(),
            free: size,
            end: size,
        }
    }

    pub(super) fn size(&self) -> u64 {
        self.end
    }

    pub(super) fn is_empty(&self) -> bool {
        self.taken.is_empty()
    }

    /// Takes the first gap that holds `size` bytes at `alignment`, a power of
    /// two, and returns its offset.
    pub(super) fn take(&mut self, size: u64, alignment: u64, name: &str) -> Option<u64> {
        if size > self.free {
            return None;
        }
        let mut gap_start = 0_u64;
        for index in 0..=self.taken.len() {
            let gap_end = self
                .taken
                .get(index)
                .map_or(self.end, |next| next.range.start);
            let start = gap_start.checked_next_multiple_of(alignment)?;
            let end = start.checked_add(size)?;
            if end <= gap_end {
                self.free -= size;
                self.taken.insert(
                    index,
                    Taken {
                        range: start..end,
                        name: name.into(),
                    },
                );
                return Some(start);
            }
            gap_start = self.taken.get(index)?.range.end;
        }
        None
    }

    /// Gives back the range that [`Self::take`] placed at `offset`.
    pub(super) fn give_back(&mut self, offset: u64) {
        match self
            .taken
            .binary_search_by_key(&offset, |taken| taken.range.start)
        {
            Ok(index) => {
                let range = self.taken.remove(index).range;
                self.free += range.end - range.start;
            }
            Err(_) => debug_assert!(false, "no resource holds memory at offset {offset}"),
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, Range<u64>)> {
        self.taken
            .iter()
            .map(|taken| (&*taken.name, taken.range.clone()))
    }
}

/// The size of the next block of a memory type whose shared blocks hold `held`
/// bytes: a sixteenth of them, a power of two within `sizes`. A small app
/// reserves little beside what it uses, and a large one makes few blocks.
pub(super) fn next_block_size(held: u64, sizes: &Range<u64>) -> u64 {
    (held / 16)
        .checked_next_power_of_two()
        .unwrap_or(sizes.end)
        .clamp(sizes.start, sizes.end)
}

#[cfg(test)]
#[path = "../tests/memory_block_tests.rs"]
mod tests;
