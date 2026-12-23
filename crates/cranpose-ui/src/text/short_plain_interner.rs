use std::sync::Arc;

use cranpose_text::{AnnotatedString, RenderString};

const SHORT_PLAIN_BUCKETS: usize = 2048;
const SHORT_PLAIN_IDLE_PASSES: u64 = 30;
pub(super) const SHORT_PLAIN_MAX_BYTES: usize = 15;

// Two-way direct-mapped table that shares short plain strings created within
// initial node construction. Unshared entries clear on `begin_pass` so dynamic
// steady-state updates never observe pinned `Arc`s, while shared strings stay
// warm across active passes and the table drops when idle.
type InternBucket = [Option<Arc<RenderString>>; 2];

// How many buckets one word of `InternTable::filled` covers.
const WORD_BUCKETS: usize = 64;

struct InternTable {
    buckets: Box<[InternBucket; SHORT_PLAIN_BUCKETS]>,
    // The buckets that hold a string, a bit each: a pass sweeps these alone.
    filled: [u64; SHORT_PLAIN_BUCKETS / WORD_BUCKETS],
}

impl InternTable {
    fn new() -> Self {
        Self {
            buckets: vec![[None, None]; SHORT_PLAIN_BUCKETS]
                .into_boxed_slice()
                .try_into()
                .expect("the vector has a bucket for each index"),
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
                let bucket = &mut buckets[index as usize];
                for slot in bucket.iter_mut() {
                    slot.take_if(|shared| Arc::strong_count(shared) <= 2);
                }
                if bucket.iter().all(Option::is_none) {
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
        create: impl FnOnce() -> AnnotatedString,
    ) -> AnnotatedString {
        if text.is_empty() || text.len() > SHORT_PLAIN_MAX_BYTES {
            return create();
        }
        self.idle_passes = 0;
        let table = self.table.get_or_insert_with(InternTable::new);
        let index = bucket_index(text);
        let bucket = &mut table.buckets[index];
        for shared in bucket.iter().flatten() {
            if shared.text() == text {
                return AnnotatedString::from(Arc::clone(shared));
            }
        }
        let created = create();
        let victim = match (&bucket[0], &bucket[1]) {
            (None, _) => 0,
            (_, None) => 1,
            (Some(a), Some(b)) => usize::from(Arc::strong_count(b) < Arc::strong_count(a)),
        };
        bucket[victim] = Some(Arc::clone(created.render_string()));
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

// The bucket of `text`, which has 1 to `SHORT_PLAIN_MAX_BYTES` bytes: its
// first and its last bytes, which overlap in most texts, are all of them.
#[inline]
fn bucket_index(text: &str) -> usize {
    use std::hash::Hasher;

    let bytes = text.as_bytes();
    let mut hasher = cranpose_ui_graphics::FxHasher::default();
    if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
        hasher.write_u64(u64::from_le_bytes(*first));
        hasher.write_u64(u64::from_le_bytes(*last));
    } else if let (Some(first), Some(last)) = (bytes.first_chunk(), bytes.last_chunk()) {
        hasher.write_u32(u32::from_le_bytes(*first));
        hasher.write_u32(u32::from_le_bytes(*last));
    } else {
        for &byte in bytes {
            hasher.write_u8(byte);
        }
    }
    usize::try_from(hasher.finish() & (SHORT_PLAIN_BUCKETS as u64 - 1)).unwrap_or(0)
}
