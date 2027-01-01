// The lists that hold what groups own: the names of their remembered values
// and the records of their nodes. The entries of one group lie together, in
// a run that the group names by its first place and its length. A run stays
// where it is while other groups come, go and move, so a change of a group
// touches no entry of another one. The places of what left stay vacant until
// the list is packed.

use std::{mem, ops::Range};

use super::{DetachedGroup, GroupRecord, checked_usize_to_u32};
use crate::collections::growth_slack::GrowthSlack;

pub(in crate::slot) trait RunEntry: Copy {
    // What a vacant place holds. No run holds one.
    const VACANT: Self;

    fn is_vacant(self) -> bool;

    // The part of the entry that says whether it is vacant. Any number but
    // the one of a vacant place may stand there while the list is packed.
    fn word(&mut self) -> &mut u32;
}

pub(in crate::slot) struct RunList<T> {
    places: Vec<T>,
    vacant: usize,
    // As many places as the list had when the last pass with vacant places
    // ended, and those that moved runs took at its end since then. So what
    // the list has more came new.
    pass_floor: usize,
}

impl<T> Default for RunList<T> {
    fn default() -> Self {
        Self {
            places: Vec::new(),
            vacant: 0,
            pass_floor: 0,
        }
    }
}

impl<T: RunEntry> RunList<T> {
    // How many entries the runs hold.
    #[inline]
    pub(in crate::slot) fn len(&self) -> usize {
        self.places.len() - self.vacant
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn counts_its_vacant_places(&self) -> bool {
        self.entries().count() == self.len()
    }

    // Every place of the list, the vacant ones too.
    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn places(&self) -> &[T] {
        &self.places
    }

    // The entries, in the order of their places.
    pub(in crate::slot) fn entries(&self) -> impl Iterator<Item = T> + '_ {
        self.places
            .iter()
            .copied()
            .filter(|place| !place.is_vacant())
    }

    pub(in crate::slot) fn entries_mut(&mut self) -> impl Iterator<Item = &mut T> + '_ {
        self.places.iter_mut().filter(|place| !place.is_vacant())
    }

    pub(in crate::slot) fn capacity(&self) -> usize {
        self.places.capacity()
    }

    // Where the run of a new group starts.
    #[inline]
    pub(in crate::slot) fn end(&self) -> u32 {
        checked_usize_to_u32(self.places.len(), "run start")
    }

    #[inline]
    pub(in crate::slot) fn raw_len(&self) -> usize {
        self.places.len()
    }

    #[inline]
    pub(in crate::slot) fn push_at_end(&mut self, entry: T) {
        self.places.push(entry);
    }

    #[inline]
    pub(in crate::slot) fn get(&self, place: usize) -> Option<&T> {
        self.places.get(place)
    }

    // The run of `len` entries at `start`; `None` for one outside the list.
    #[inline]
    pub(in crate::slot) fn run(&self, start: u32, len: u32) -> Option<&[T]> {
        if len == 0 {
            return Some(&[]);
        }
        self.places.get(places_of(start, len)?)
    }

    #[inline]
    pub(in crate::slot) fn run_mut(&mut self, start: u32, len: u32) -> Option<&mut [T]> {
        if len == 0 {
            return Some(&mut []);
        }
        self.places.get_mut(places_of(start, len)?)
    }

    // Puts `entry` at `offset` of the run and returns where the run starts
    // then: a run with no vacant place after it moves to the end of the list.
    #[inline]
    pub(in crate::slot) fn insert(&mut self, start: u32, len: u32, offset: u32, entry: T) -> u32 {
        if len == 0 && self.vacant == 0 {
            let start = self.end();
            self.places.push(entry);
            return start;
        }
        let start = if start as usize + len as usize == self.places.len() {
            self.places.push(entry);
            start
        } else {
            self.append_before_other_runs(start, len, entry)
        };
        if offset < len
            && let Some(moved) = self.run_mut(start + offset, len + 1 - offset)
        {
            moved.rotate_right(1);
        }
        start
    }

    #[inline(never)]
    fn append_before_other_runs(&mut self, start: u32, len: u32, entry: T) -> u32 {
        let run = start as usize..start as usize + len as usize;
        if let Some(place) = self.places.get_mut(run.end)
            && place.is_vacant()
        {
            *place = entry;
            self.vacant -= 1;
            return start;
        }
        let moved = self.end();
        if run.is_empty() {
            self.places.push(entry);
            return moved;
        }
        // A run that grew once between other runs grows again: it takes room
        // for as many entries as it holds.
        let before = self.places[..run.start].iter().rev();
        let room = before
            .take(run.len())
            .take_while(|place| place.is_vacant())
            .count();
        if room > 0 {
            let start = run.start - room;
            self.places.copy_within(run.clone(), start);
            self.places[start + run.len()] = entry;
            self.places[start + run.len() + 1..run.end].fill(T::VACANT);
            self.vacant -= 1;
            return checked_usize_to_u32(start, "run start");
        }
        self.places.reserve(run.len() * 2 + 1);
        self.places.extend_from_within(run.clone());
        self.places.push(entry);
        self.places.resize(self.places.len() + run.len(), T::VACANT);
        self.pass_floor += run.len() * 2;
        self.vacant += run.len();
        self.vacate(run);
        moved
    }

    // Puts a run of `entries` at the end of the list and returns its start.
    pub(in crate::slot) fn push_run(&mut self, entries: impl IntoIterator<Item = T>) -> u32 {
        let start = self.end();
        self.places.extend(entries);
        start
    }

    // Lets go of the entries of the run from `offset` on.
    pub(in crate::slot) fn truncate(&mut self, start: u32, len: u32, offset: u32) {
        let run = start as usize + offset as usize..start as usize + len as usize;
        if !run.is_empty() {
            self.vacate(run);
        }
    }

    fn vacate(&mut self, run: Range<usize>) {
        if run.end < self.places.len() {
            self.vacant += run.len();
            self.places[run].fill(T::VACANT);
            return;
        }
        self.places.truncate(run.start);
        let kept = self
            .places
            .iter()
            .rposition(|place| !place.is_vacant())
            .map_or(0, |last| last + 1);
        self.vacant -= self.places.len() - kept;
        self.places.truncate(kept);
        self.pass_floor = self.pass_floor.min(kept);
    }

    #[inline]
    pub(in crate::slot) fn has_vacant_places(&self) -> bool {
        self.vacant > 0
    }

    // Ends a pass of a list with vacant places and answers whether packing it
    // pays. The walk over all `groups` that packing takes costs less than
    // what left the list since the last walk did. The pass added little, so
    // its frame has room for the walk. A list to which every pass adds much
    // is packed once it is mostly vacant.
    pub(in crate::slot) fn ends_pass(&mut self, groups: usize) -> bool {
        let added = self.places.len() - self.pass_floor;
        self.pass_floor = self.places.len();
        let live = self.len();
        let few = live.max(groups / 2);
        self.vacant > few && (added <= live / 4 || self.vacant / 4 > few)
    }

    // Moves the runs together. `run` names the start and the length of the
    // run of a group. The first entry of each run changes its word for the
    // index of its group, and the start of the group holds the word
    // meanwhile. So the walk over the places finds the group of each run.
    pub(in crate::slot) fn pack(
        &mut self,
        groups: &mut [GroupRecord],
        run: impl Fn(&mut GroupRecord) -> (&mut u32, u32),
    ) {
        if self.vacant == 0 {
            return;
        }
        for (index, group) in groups.iter_mut().enumerate() {
            let (start, len) = run(group);
            if len > 0 {
                let word = self.places[*start as usize].word();
                *start = mem::replace(word, checked_usize_to_u32(index, "group of a run"));
            }
        }
        let mut place = 0;
        let mut packed = 0;
        while let Some(first) = self.places.get_mut(place) {
            if first.is_vacant() {
                place += 1;
                continue;
            }
            let word = first.word();
            let (start, len) = run(&mut groups[*word as usize]);
            *word = mem::replace(start, checked_usize_to_u32(packed, "run start"));
            let end = place + len as usize;
            if packed < place {
                self.places.copy_within(place..end, packed);
            }
            packed += len as usize;
            place = end;
        }
        self.places.truncate(packed);
        self.vacant = 0;
        self.pass_floor = packed;
    }

    pub(in crate::slot) fn clear(&mut self) {
        self.places.clear();
        self.vacant = 0;
        self.pass_floor = 0;
    }

    pub(in crate::slot) fn shrink_to_fit(&mut self) {
        self.places.shrink_to_fit();
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        self.places.capacity() * size_of::<T>()
    }
}

impl<T> GrowthSlack for RunList<T> {
    fn trim_growth_slack(&mut self) {
        self.places.trim_growth_slack();
    }
}

fn places_of(start: u32, len: u32) -> Option<Range<usize>> {
    let start = start as usize;
    Some(start..start.checked_add(len as usize)?)
}

// Takes the entries of `leaving`, groups that lay side by side in a detached
// subtree, out of its list `entries`, which holds the runs side by side in
// the order of the groups. `later` are the groups after them. `run` names
// the run of a group.
pub(in crate::slot) fn split_dense_runs<T>(
    entries: &mut Vec<T>,
    leaving: &mut [DetachedGroup],
    later: &mut [DetachedGroup],
    run: impl Fn(&mut DetachedGroup) -> (&mut u32, u32),
) -> Vec<T> {
    let mut first = None;
    let mut count = 0;
    for group in leaving {
        let (start, len) = run(group);
        if len > 0 {
            *start -= *first.get_or_insert(*start);
            count += len;
        }
    }
    let Some(taken) = first.and_then(|first| places_of(first, count)) else {
        return Vec::new();
    };
    for group in later {
        let (start, len) = run(group);
        if len > 0 {
            *start -= count;
        }
    }
    entries.drain(taken).collect()
}
