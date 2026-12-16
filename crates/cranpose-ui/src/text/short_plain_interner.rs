use std::sync::Arc;

use cranpose_text::{AnnotatedString, RenderString};

const SHORT_PLAIN_BUCKETS: usize = 2048;
const SHORT_PLAIN_IDLE_PASSES: u64 = 30;
pub(super) const SHORT_PLAIN_MAX_BYTES: usize = 15;

// Two-way direct-mapped table that shares short plain strings created within
// initial node construction. Unshared entries clear on `begin_pass` so dynamic
// steady-state updates never observe pinned `Arc`s, while shared strings stay
// warm across active passes and the backing slice drops when idle.
type InternBucket = [Option<Arc<RenderString>>; 2];

pub(super) struct ShortPlainInterner {
    buckets: Option<Box<[InternBucket]>>,
    touched: bool,
    idle_passes: u64,
}

impl ShortPlainInterner {
    pub(super) const fn new() -> Self {
        Self {
            buckets: None,
            touched: false,
            idle_passes: 0,
        }
    }

    #[inline]
    fn bucket_index(text: &str) -> usize {
        use std::hash::{Hash, Hasher};

        let mut hasher = cranpose_ui_graphics::FxHasher::default();
        text.as_bytes().hash(&mut hasher);
        usize::try_from(hasher.finish() & (SHORT_PLAIN_BUCKETS as u64 - 1)).unwrap_or(0)
    }

    pub(super) fn intern(
        &mut self,
        text: &str,
        create: impl FnOnce() -> AnnotatedString,
    ) -> AnnotatedString {
        if text.is_empty() || text.len() > SHORT_PLAIN_MAX_BYTES {
            return create();
        }
        let idx = Self::bucket_index(text);
        let buckets = self
            .buckets
            .get_or_insert_with(|| vec![[None, None]; SHORT_PLAIN_BUCKETS].into_boxed_slice());
        let bucket = &mut buckets[idx];
        if let Some(shared) = &bucket[0]
            && shared.text() == text
        {
            self.touched = true;
            self.idle_passes = 0;
            return AnnotatedString::from(Arc::clone(shared));
        }
        if let Some(shared) = &bucket[1]
            && shared.text() == text
        {
            self.touched = true;
            self.idle_passes = 0;
            return AnnotatedString::from(Arc::clone(shared));
        }
        let created = create();
        let victim = match (&bucket[0], &bucket[1]) {
            (None, _) => 0,
            (_, None) => 1,
            (Some(a), Some(b)) => usize::from(Arc::strong_count(b) < Arc::strong_count(a)),
        };
        bucket[victim] = Some(Arc::clone(created.render_string()));
        self.touched = true;
        self.idle_passes = 0;
        created
    }

    pub(super) fn begin_pass(&mut self) {
        if self.touched {
            if let Some(buckets) = self.buckets.as_deref_mut() {
                for pair in buckets.iter_mut() {
                    for slot in pair.iter_mut() {
                        if slot.as_ref().is_some_and(|arc| Arc::strong_count(arc) <= 2) {
                            *slot = None;
                        }
                    }
                }
            }
            self.touched = false;
            self.idle_passes = 0;
        } else if self.buckets.is_some() {
            self.idle_passes += 1;
            if self.idle_passes >= SHORT_PLAIN_IDLE_PASSES {
                self.buckets = None;
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.buckets = None;
        self.touched = false;
        self.idle_passes = 0;
    }
}
