//! The places of a file that somebody reads now.

use std::{cmp::Reverse, ops::Range};

use crate::player::cache::PartGrid;

// A reader that just began or jumped gets half a mebibyte ahead of it. Each byte it reads in a
// row adds two bytes, up to eight mebibytes. A probe of the index at the end of a file stays
// cheap this way.
const FIRST_AHEAD: u64 = 512 * 1024;
const MOST_AHEAD: u64 = 8 * 1024 * 1024;
const KEPT_BEHIND: u64 = 1024 * 1024;
const MOST_CURSORS: usize = 4;
// A place that nobody reads during this many reads elsewhere gets no new parts.
const IDLE_AFTER: u64 = 64;

#[derive(Default)]
pub(super) struct Cursors {
    places: Vec<Cursor>,
    reads: u64,
}

struct Cursor {
    next: u64,
    in_a_row: u64,
    last_read: u64,
}

impl Cursors {
    // Notes a read at `offset`. A read within one part of a place belongs to that place.
    pub(super) fn follow(&mut self, offset: u64, grid: PartGrid) {
        self.reads += 1;
        let near = self
            .places
            .iter_mut()
            .find(|cursor| cursor.next.abs_diff(offset) <= grid.part_bytes);
        if let Some(cursor) = near {
            cursor.next = offset;
            cursor.last_read = self.reads;
            return;
        }
        if self.places.len() == MOST_CURSORS
            && let Some(oldest) = (0..MOST_CURSORS).min_by_key(|&at| self.places[at].last_read)
        {
            self.places.swap_remove(oldest);
        }
        self.places.push(Cursor {
            next: offset,
            in_a_row: 0,
            last_read: self.reads,
        });
    }

    // Moves the place at `offset` behind the `len` bytes that it got.
    pub(super) fn advance(&mut self, offset: u64, len: u64) {
        if let Some(cursor) = self.places.iter_mut().find(|cursor| cursor.next == offset) {
            cursor.next += len;
            cursor.in_a_row += len;
        }
    }

    // The part that is closest ahead of a place and for which `is_missing` holds. The place that
    // somebody read last wins.
    pub(super) fn next_missing(
        &self,
        grid: PartGrid,
        is_missing: impl Fn(u64) -> bool,
    ) -> Option<u64> {
        self.places
            .iter()
            // At EOF a short final part still contains the byte offset of the cursor.
            .filter(|cursor| cursor.next < grid.size && self.reads - cursor.last_read <= IDLE_AFTER)
            .filter_map(|cursor| {
                let window = cursor.window(grid);
                let start = window.start;
                let part = window.into_iter().find(|part| is_missing(*part))?;
                Some((part - start, Reverse(cursor.last_read), part))
            })
            .min()
            .map(|(_, _, part)| part)
    }

    // How far a part is from the closest place. A part behind a place counts more.
    pub(super) fn distance(&self, part: u64, grid: PartGrid) -> u64 {
        self.places
            .iter()
            .map(|cursor| {
                let at = grid.part_at(cursor.next);
                if part >= at {
                    part - at
                } else {
                    (at - part) * (MOST_AHEAD / KEPT_BEHIND)
                }
            })
            .min()
            .unwrap_or(0)
    }
}

impl Cursor {
    fn window(&self, grid: PartGrid) -> Range<u64> {
        let ahead = (FIRST_AHEAD + 2 * self.in_a_row).min(MOST_AHEAD);
        let end = self.next.saturating_add(ahead).min(grid.size);
        grid.part_at(self.next)..end.div_ceil(grid.part_bytes)
    }
}

// The most parts that wait in memory for the disk or for a reader.
pub(super) fn most_in_memory(grid: PartGrid) -> usize {
    let bytes = MOST_CURSORS as u64 * (MOST_AHEAD + KEPT_BEHIND);
    usize::try_from(bytes / grid.part_bytes).map_or(1, |parts| parts.max(1))
}

// The most parts in memory at which a download still asks for more.
pub(super) fn most_unsaved(grid: PartGrid) -> usize {
    usize::try_from(MOST_AHEAD / grid.part_bytes).map_or(1, |parts| parts.max(1))
}
