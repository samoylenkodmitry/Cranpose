//! Flat `Vec<u32>` storage for every parent layout node's bound child list.
//!
//! Each live parent stores one `Option<ChildSpan>` (4 B) in its `PartsSlot`.
//! A span begins with a header word `(class << 27) | len`, followed by `len`
//! pairs of `(index, generation)` words encoding 8 B `PartsHandle` entries.
//! Reads go by word offset under a short borrow so callbacks can grow the
//! pool freely; frees during an active layout read defer until the outermost
//! `LayoutReadGuard` exits.

use std::num::NonZeroU32;

use super::parts_handle::{
    CHILD_SPAN_COMPACT_MIN_WORDS, CHILD_SPAN_GROW_STEP_WORDS, ChildSpanEntry, PARTS_HANDLE_WORDS,
    PartsHandle,
};

const ENTRY_WORDS: usize = PARTS_HANDLE_WORDS;
const LEN_BITS: u32 = 27;
const LEN_MASK: u32 = (1 << LEN_BITS) - 1;
const CLASS_SHIFT: u32 = LEN_BITS;
const SMALL_CAPS: [usize; 8] = [1, 2, 3, 4, 6, 8, 12, 16];
const NUM_CLASSES: usize = 28;
const COMPACT_MIN_CAPACITY_WORDS: usize = CHILD_SPAN_COMPACT_MIN_WORDS;

// One-based word offset of a parent's child span in `ChildSpanPool::words`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChildSpan(NonZeroU32);

const _: () = assert!(
    size_of::<Option<ChildSpan>>() == 4,
    "Option<ChildSpan> stays 4 B"
);

impl ChildSpan {
    #[inline]
    fn from_offset(word_offset: usize) -> Self {
        let one_based = u32::try_from(word_offset)
            .ok()
            .and_then(|offset| offset.checked_add(1))
            .and_then(NonZeroU32::new)
            .expect("child span pool offset overflow");
        Self(one_based)
    }

    #[inline]
    fn offset(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

#[inline]
fn class_for(cap: usize) -> usize {
    if cap <= 4 {
        return cap.saturating_sub(1);
    }
    if cap <= 6 {
        return 4;
    }
    if cap <= 8 {
        return 5;
    }
    if cap <= 12 {
        return 6;
    }
    if cap <= 16 {
        return 7;
    }
    let next_pow2 = cap.next_power_of_two();
    let shift = next_pow2.trailing_zeros() as usize;
    let class = shift - 4 + 7;
    assert!(class < NUM_CLASSES, "child span capacity class overflow");
    class
}

#[inline]
fn class_cap(class: usize) -> usize {
    if class < SMALL_CAPS.len() {
        SMALL_CAPS[class]
    } else {
        16usize << (class - 7)
    }
}

#[inline]
fn span_words_for_class(class: usize) -> usize {
    1 + class_cap(class) * ENTRY_WORDS
}

#[inline]
fn encode_header(class: usize, len: usize) -> u32 {
    debug_assert!(
        len <= LEN_MASK as usize,
        "child span length fits in 27 bits"
    );
    debug_assert!(class < NUM_CLASSES, "child span class fits in 5 bits");
    let class_u32 = u32::try_from(class).expect("child span class fits in u32");
    let len_u32 = u32::try_from(len).expect("child span length fits in u32");
    (class_u32 << CLASS_SHIFT) | len_u32
}

#[inline]
pub(crate) fn decode_entry(entry: ChildSpanEntry) -> Option<PartsHandle> {
    PartsHandle::from_raw(entry)
}

pub(crate) struct ChildSpanPool {
    words: Vec<u32>,
    free_lists: Vec<Vec<ChildSpan>>,
    deferred_frees: Vec<ChildSpan>,
    live_spans: usize,
    live_words: usize,
}

impl ChildSpanPool {
    pub(crate) const fn new() -> Self {
        Self {
            words: Vec::new(),
            free_lists: Vec::new(),
            deferred_frees: Vec::new(),
            live_spans: 0,
            live_words: 0,
        }
    }

    #[inline]
    pub(crate) fn len_u32(&self, span: ChildSpan) -> u32 {
        self.words[span.offset()] & LEN_MASK
    }

    #[inline]
    pub(crate) fn len(&self, span: ChildSpan) -> usize {
        self.len_u32(span) as usize
    }

    #[inline]
    fn class_of(&self, span: ChildSpan) -> usize {
        (self.words[span.offset()] >> CLASS_SHIFT) as usize
    }

    #[inline]
    pub(crate) fn get(&self, span: ChildSpan, index: usize) -> Option<PartsHandle> {
        decode_entry(*self.entries(span).get(index)?)
    }

    #[inline]
    pub(crate) fn entries(&self, span: ChildSpan) -> &[ChildSpanEntry] {
        let start = span.offset();
        let len = (self.words[start] & LEN_MASK) as usize;
        self.words[start + 1..start + 1 + len * ENTRY_WORDS]
            .as_chunks::<ENTRY_WORDS>()
            .0
    }

    #[inline]
    pub(crate) fn swap(&mut self, span: ChildSpan, a: usize, b: usize) {
        if a == b {
            return;
        }
        let start = span.offset();
        let base_a = start + 1 + a * ENTRY_WORDS;
        let base_b = start + 1 + b * ENTRY_WORDS;
        for word in 0..ENTRY_WORDS {
            self.words.swap(base_a + word, base_b + word);
        }
    }

    #[inline]
    pub(crate) fn truncate(&mut self, span: ChildSpan, new_len: usize) {
        let start = span.offset();
        let class = (self.words[start] >> CLASS_SHIFT) as usize;
        debug_assert!(
            new_len <= (self.words[start] & LEN_MASK) as usize,
            "truncate length must not exceed span length"
        );
        self.words[start] = encode_header(class, new_len);
    }

    // Writes `handle` directly into `index` of a pre-sized span without
    // updating the header word on every element; caller commits the length
    // once via `set_len`.
    #[inline]
    pub(crate) fn write_fresh_entry(&mut self, span: ChildSpan, index: usize, handle: PartsHandle) {
        let start = span.offset();
        debug_assert!(
            index < class_cap(self.class_of(span)),
            "fresh child span entry index must fit within span capacity"
        );
        let raw = handle.to_raw();
        let base = start + 1 + index * ENTRY_WORDS;
        self.words[base..base + ENTRY_WORDS].copy_from_slice(&raw);
    }

    #[inline]
    pub(crate) fn set_len(&mut self, span: ChildSpan, len: usize) {
        let start = span.offset();
        let class = (self.words[start] >> CLASS_SHIFT) as usize;
        debug_assert!(
            len <= class_cap(class),
            "child span length must fit within span capacity"
        );
        self.words[start] = encode_header(class, len);
    }

    pub(crate) fn alloc(&mut self, min_cap: usize) -> ChildSpan {
        let class = class_for(min_cap.max(1));
        let span_words = span_words_for_class(class);
        self.live_spans += 1;
        self.live_words += span_words;
        if let Some(span) = self.free_lists.get_mut(class).and_then(Vec::pop) {
            self.words[span.offset()] = encode_header(class, 0);
            return span;
        }
        let start = self.words.len();
        let needed = start + span_words;
        if let Some(step) = CHILD_SPAN_GROW_STEP_WORDS
            && needed > self.words.capacity()
        {
            let target = needed.next_multiple_of(step);
            self.words.reserve_exact(target - self.words.len());
        }
        self.words.resize(needed, 0);
        self.words[start] = encode_header(class, 0);
        ChildSpan::from_offset(start)
    }

    pub(crate) fn ensure_capacity(
        &mut self,
        current: Option<ChildSpan>,
        needed: usize,
    ) -> ChildSpan {
        let needed = needed.max(1);
        let Some(span) = current else {
            return self.alloc(needed);
        };
        let old_class = self.class_of(span);
        if class_cap(old_class) >= needed {
            return span;
        }
        let old_start = span.offset();
        let old_len = (self.words[old_start] & LEN_MASK) as usize;
        let next = self.alloc(needed);
        let next_start = next.offset();
        let next_class = (self.words[next_start] >> CLASS_SHIFT) as usize;
        self.words[next_start] = encode_header(next_class, old_len);
        if old_len > 0 {
            let copy_words = old_len * ENTRY_WORDS;
            self.words
                .copy_within(old_start + 1..old_start + 1 + copy_words, next_start + 1);
        }
        self.free(span);
        next
    }

    pub(crate) fn push(&mut self, span: ChildSpan, handle: PartsHandle) -> ChildSpan {
        let start = span.offset();
        let header = self.words[start];
        let len = (header & LEN_MASK) as usize;
        let class = (header >> CLASS_SHIFT) as usize;
        let span = if len < class_cap(class) {
            span
        } else {
            self.ensure_capacity(Some(span), len + 1)
        };
        let start = span.offset();
        let class = (self.words[start] >> CLASS_SHIFT) as usize;
        let raw = handle.to_raw();
        let base = start + 1 + len * ENTRY_WORDS;
        self.words[base..base + ENTRY_WORDS].copy_from_slice(&raw);
        self.words[start] = encode_header(class, len + 1);
        span
    }

    pub(crate) fn free(&mut self, span: ChildSpan) {
        let active_read = crate::thread_state::cells(|cells| {
            let active = cells.layout_read_depth.get() > 0;
            if active {
                cells.has_deferred_child_spans.set(true);
            }
            active
        });
        if active_read {
            self.deferred_frees.push(span);
        } else {
            self.release_now(span);
        }
    }

    pub(crate) fn flush_deferred_frees(&mut self) {
        while let Some(span) = self.deferred_frees.pop() {
            self.release_now(span);
        }
        crate::thread_state::cells(|cells| cells.has_deferred_child_spans.set(false));
        if self.live_spans == 0 && self.deferred_frees.capacity() > COMPACT_MIN_CAPACITY_WORDS {
            self.deferred_frees.shrink_to(0);
        }
    }

    fn release_now(&mut self, span: ChildSpan) {
        let start = span.offset();
        let class = (self.words[start] >> CLASS_SHIFT) as usize;
        let span_words = span_words_for_class(class);
        self.live_spans -= 1;
        self.live_words -= span_words;
        if self.live_spans == 0 {
            self.words.clear();
            for list in &mut self.free_lists {
                list.clear();
            }
            if self.words.capacity() > COMPACT_MIN_CAPACITY_WORDS {
                self.words.shrink_to(0);
                self.free_lists.clear();
                self.free_lists.shrink_to(0);
            }
            return;
        }
        if start + span_words == self.words.len() {
            self.words.truncate(start);
        } else {
            if self.free_lists.len() <= class {
                self.free_lists.resize_with(class + 1, Vec::new);
            }
            self.free_lists[class].push(span);
        }
    }

    pub(crate) fn should_compact(&self) -> bool {
        self.deferred_frees.is_empty()
            && self.words.capacity() > COMPACT_MIN_CAPACITY_WORDS
            && self.live_words.saturating_mul(4) < self.words.capacity()
    }

    // Rewrites every live parent's span tightly into a fresh `Vec<u32>` so
    // leaving a large screen returns pool memory even while a small screen
    // stays alive. Caller must ensure `layout_read_depth == 0`.
    pub(crate) fn compact_with(
        &mut self,
        mut visit_live: impl FnMut(&mut dyn FnMut(ChildSpan) -> ChildSpan),
    ) {
        debug_assert!(
            self.deferred_frees.is_empty(),
            "deferred child span frees must drain before compaction"
        );
        let old_words = std::mem::take(&mut self.words);
        let mut new_words = Vec::with_capacity(self.live_words);
        let mut new_live_spans = 0usize;
        self.free_lists.clear();
        self.free_lists.shrink_to(0);
        let mut rewrite = |old_span: ChildSpan| -> ChildSpan {
            let old_start = old_span.offset();
            let len = (old_words[old_start] & LEN_MASK) as usize;
            let class = class_for(len.max(1));
            let span_words = span_words_for_class(class);
            let new_start = new_words.len();
            new_words.resize(new_start + span_words, 0);
            new_words[new_start] = encode_header(class, len);
            if len > 0 {
                let copy = len * ENTRY_WORDS;
                new_words[new_start + 1..new_start + 1 + copy]
                    .copy_from_slice(&old_words[old_start + 1..old_start + 1 + copy]);
            }
            new_live_spans += 1;
            ChildSpan::from_offset(new_start)
        };
        visit_live(&mut rewrite);
        self.live_spans = new_live_spans;
        self.live_words = new_words.len();
        self.words = new_words;
    }
}
