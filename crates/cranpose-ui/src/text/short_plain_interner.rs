use std::{num::NonZeroU16, sync::Arc};

use cranpose_text::{AnnotatedString, HashedPlainStr, RenderString};

// 48 KB on a 64-bit target, 32 on a 32-bit one and 16 on a board, whose
// screens show few texts.
const SHORT_PLAIN_BUCKETS: usize = if cfg!(target_os = "espidf") {
    1024
} else {
    2048
};
const SHORT_PLAIN_IDLE_PASSES: u64 = 30;
pub(crate) const SHORT_PLAIN_MAX_BYTES: usize = 15;

// A string's part of its hash that a bucket's index leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tag(NonZeroU16);

impl Tag {
    fn of(hash: u64) -> Self {
        let [.., low, high] = hash.to_le_bytes();
        Self(NonZeroU16::MIN | u16::from_le_bytes([low, high]))
    }
}

// Two short plain strings that initial text nodes share, each beside the tag
// at its place in `tags`. A free place takes any string. A full bucket takes
// one at its second sight and keeps the tag of the last one seen once: a
// screen of thousands of different labels leaves two strings a bucket behind
// at most, and a look past the strings of others reads none of them.
#[derive(Debug, Default)]
struct InternBucket {
    held: [Option<Arc<RenderString>>; 2],
    tags: [Option<Tag>; 2],
    seen: Option<Tag>,
}

impl InternBucket {
    #[inline]
    fn find(&self, tag: Tag, text: &str) -> Option<&Arc<RenderString>> {
        if self.tags[0] == Some(tag)
            && let Some(shared) = &self.held[0]
            && shared.text() == text
        {
            return Some(shared);
        }
        if self.tags[1] == Some(tag)
            && let Some(shared) = &self.held[1]
            && shared.text() == text
        {
            return Some(shared);
        }
        None
    }

    fn is_full(&self) -> bool {
        self.held.iter().all(Option::is_some)
    }

    // Whether this is the second sight in a row of a string with `tag`.
    fn seen_twice(&mut self, tag: Tag) -> bool {
        let twice = self.seen == Some(tag);
        self.seen = if twice { None } else { Some(tag) };
        twice
    }

    // Holds `string` in the place of none, or of the one that fewer texts
    // share.
    fn hold(&mut self, tag: Tag, string: Arc<RenderString>) {
        let place = match &self.held {
            [None, _] => 0,
            [_, None] => 1,
            [Some(a), Some(b)] => usize::from(Arc::strong_count(b) < Arc::strong_count(a)),
        };
        self.held[place] = Some(string);
        self.tags[place] = Some(tag);
    }

    // Lets go of the strings that no text shares and tells whether none is
    // left.
    fn sweep(&mut self) -> bool {
        for held in &mut self.held {
            held.take_if(|shared| Arc::strong_count(shared) <= 2);
        }
        self.held.iter().all(Option::is_none)
    }
}

// How many buckets one word of `InternTable::filled` covers.
const WORD_BUCKETS: usize = 64;

// A table of strings that clears its unshared ones on `begin_pass`, so dynamic
// steady-state updates never observe pinned `Arc`s, while shared strings stay
// warm across active passes and the table drops when idle.
struct InternTable {
    buckets: Box<[InternBucket; SHORT_PLAIN_BUCKETS]>,
    // The buckets that hold a string, a bit each: a pass sweeps these alone.
    filled: [u64; SHORT_PLAIN_BUCKETS / WORD_BUCKETS],
}

impl InternTable {
    fn new() -> Self {
        Self {
            buckets: std::iter::repeat_with(InternBucket::default)
                .take(SHORT_PLAIN_BUCKETS)
                .collect::<Box<[InternBucket]>>()
                .try_into()
                .expect("the slice has a bucket for each index"),
            filled: [0; SHORT_PLAIN_BUCKETS / WORD_BUCKETS],
        }
    }

    // Lets go of the strings that no text shares.
    fn sweep(&mut self) {
        let (words, _) = self.buckets.as_chunks_mut::<WORD_BUCKETS>();
        for (buckets, filled) in words.iter_mut().zip(&mut self.filled) {
            let mut unswept = *filled;
            while unswept != 0 {
                let index = unswept.trailing_zeros();
                unswept &= unswept - 1;
                if buckets[index as usize].sweep() {
                    *filled &= !(1 << index);
                }
            }
        }
    }
}

pub(super) struct ShortPlainInterner {
    table: Option<InternTable>,
    // The passes since the last one that interned a string, which is none
    // while the pass that runs interned some.
    idle_passes: u64,
}

impl ShortPlainInterner {
    pub(super) const fn new() -> Self {
        Self {
            table: None,
            idle_passes: 0,
        }
    }

    pub(super) fn intern(
        &mut self,
        text: &str,
        create: impl FnOnce(HashedPlainStr<'_>) -> AnnotatedString,
    ) -> AnnotatedString {
        if text.is_empty() {
            return AnnotatedString::default();
        }
        let hashed = HashedPlainStr::new(text);
        if text.len() > SHORT_PLAIN_MAX_BYTES {
            return create(hashed);
        }
        self.idle_passes = 0;
        let table = self.table.get_or_insert_with(InternTable::new);
        let hash = hashed.render_hash();
        let mixed = hash ^ (hash >> 32);
        let index = usize::try_from(mixed & (SHORT_PLAIN_BUCKETS as u64 - 1)).unwrap_or(0);
        let bucket = &mut table.buckets[index];
        let tag = Tag::of(hash);
        if let Some(shared) = bucket.find(tag, text) {
            return AnnotatedString::from(Arc::clone(shared));
        }
        let created = create(hashed);
        if bucket.is_full() && !bucket.seen_twice(tag) {
            return created;
        }
        bucket.hold(tag, Arc::clone(created.render_string()));
        table.filled[index / WORD_BUCKETS] |= 1 << (index % WORD_BUCKETS);
        created
    }

    pub(super) fn begin_pass(&mut self) {
        let Some(table) = &mut self.table else {
            return;
        };
        if self.idle_passes == 0 {
            table.sweep();
        }
        self.idle_passes += 1;
        if self.idle_passes > SHORT_PLAIN_IDLE_PASSES {
            self.clear();
        }
    }

    pub(super) fn clear(&mut self) {
        self.table = None;
    }
}
