/// The frames a retained texture may go unused before it is released: long
/// enough to outlast a scroll back or a paused animation, short enough that
/// textures a scene has moved past -- another scale, content it no longer
/// shows, a burst of surfaces at startup -- do not hold memory until a
/// budget fills.
pub(crate) const IDLE_FRAMES: u64 = 120;

/// Items handed back for reuse, oldest first, each stamped with the frame
/// it came back in.
pub(crate) struct IdlePool<T> {
    available: Vec<(T, u64)>,
    frame: u64,
}

impl<T> Default for IdlePool<T> {
    fn default() -> Self {
        Self {
            available: Vec::new(),
            frame: 0,
        }
    }
}

impl<T> IdlePool<T> {
    /// Takes the oldest item `matches` accepts.
    pub(crate) fn take(&mut self, matches: impl Fn(&T) -> bool) -> Option<T> {
        let index = self.available.iter().position(|(item, _)| matches(item))?;
        Some(self.available.remove(index).0)
    }

    /// Hands `item` back, then drops the oldest items while more than
    /// `max_len` are held or, beyond the newest, they weigh more than
    /// `max_bytes`.
    pub(crate) fn put(
        &mut self,
        item: T,
        max_len: usize,
        max_bytes: u64,
        bytes: impl Fn(&T) -> u64,
    ) {
        self.put_keeping(item, (max_len, max_bytes), bytes, |_| false, drop);
    }

    // `put`, where the byte rule passes over the items `kept` accepts and
    // hands each item it drops to `dropped`.
    pub(crate) fn put_keeping(
        &mut self,
        item: T,
        (max_len, max_bytes): (usize, u64),
        bytes: impl Fn(&T) -> u64,
        kept: impl Fn(&T) -> bool,
        mut dropped: impl FnMut(T),
    ) {
        self.available.push((item, self.frame));
        let excess = self.available.len().saturating_sub(max_len);
        self.available.drain(..excess);
        let mut held: u64 = self.iter().map(&bytes).sum();
        let mut index = 0;
        while held > max_bytes && index + 1 < self.available.len() {
            if kept(&self.available[index].0) {
                index += 1;
                continue;
            }
            let (item, _) = self.available.remove(index);
            held = held.saturating_sub(bytes(&item));
            dropped(item);
        }
    }

    // Drops oldest items until total weight fits `max_bytes`, including the
    // final entry when even one item exceeds the shared renderer budget.
    pub(crate) fn trim_to_bytes(&mut self, max_bytes: u64, bytes: impl Fn(&T) -> u64) {
        let mut held: u64 = self.iter().map(&bytes).sum();
        while held > max_bytes && !self.available.is_empty() {
            let (dropped, _) = self.available.remove(0);
            held = held.saturating_sub(bytes(&dropped));
        }
    }

    /// Ends a frame like [`Self::end_frame`], after dropping the oldest of
    /// the items handed back before this frame while more than `max_idle` of
    /// them are held. The items this frame handed back all wait for the
    /// next frame.
    pub(crate) fn end_frame_keeping(&mut self, max_idle: usize) {
        if !self.available.is_empty() {
            let earlier = self
                .available
                .partition_point(|(_, returned)| *returned < self.frame);
            let excess = earlier.saturating_sub(max_idle);
            if excess > 0 {
                self.available.drain(..excess);
            }
        }
        self.end_frame();
    }

    /// Ends a frame, dropping every item no frame has taken back out for
    /// [`IDLE_FRAMES`].
    pub(crate) fn end_frame(&mut self) {
        self.frame += 1;
        if !self.available.is_empty() {
            let oldest_kept = self.frame.saturating_sub(IDLE_FRAMES);
            self.available
                .retain(|(_, returned)| *returned >= oldest_kept);
        }
    }

    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.available.iter().map(|(item, _)| item)
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.available.iter_mut().map(|(item, _)| item)
    }

    pub(crate) fn len(&self) -> usize {
        self.available.len()
    }

    // forwards on purpose: encapsulates private `available` Vec for pool draining on hide/OOM
    pub(crate) fn clear(&mut self) {
        self.available.clear();
    }
}

/// The most a frame of the last [`IDLE_FRAMES`] asked for. A busier frame
/// raises it at once; once the peak is that old, it follows the frames that
/// came since.
#[derive(Default)]
pub(crate) struct RecentPeak {
    frame: u64,
    peak: u64,
    frames_since_peak: u64,
}

impl RecentPeak {
    /// Raises what this frame asks for to at least `amount`.
    pub(crate) fn reach(&mut self, amount: u64) {
        self.frame = self.frame.max(amount);
    }

    /// The peak, or this frame's demand when that is higher.
    pub(crate) fn value(&self) -> u64 {
        self.peak.max(self.frame)
    }

    #[inline]
    pub(crate) fn end_frame(&mut self) {
        if self.frame == 0 && self.peak == 0 {
            return;
        }
        self.frames_since_peak = self.frames_since_peak.saturating_add(1);
        if self.frame >= self.peak || self.frames_since_peak > IDLE_FRAMES {
            self.peak = self.frame;
            self.frames_since_peak = 0;
        }
        self.frame = 0;
    }

    #[inline(never)]
    fn shrink_target(&mut self, len: usize, cap: usize, elem_size: usize) -> Option<usize> {
        self.reach(len as u64);
        self.end_frame();
        let target = usize::try_from(self.value()).unwrap_or(usize::MAX);
        (cap.saturating_mul(elem_size) > MIN_SHRINK_BYTES && cap > target.saturating_mul(2))
            .then_some(target)
    }
}

/// A vector a renderer fills again every frame, keeping its capacity between
/// frames so it never reallocates. Once the frames that need the most have
/// passed [`IDLE_FRAMES`] ago, it gives back what is over twice the recent
/// peak: a burst at startup or a scene the app has left holds no memory,
/// and a frame that needs a little more than the peak doubles back within
/// the bound, so nothing shrinks and grows from frame to frame.
pub(crate) struct FrameScratch<T> {
    items: Vec<T>,
    peak: RecentPeak,
}

impl<T> Default for FrameScratch<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            peak: RecentPeak::default(),
        }
    }
}

impl<T> FrameScratch<T> {
    // The vector emptied for items of another lifetime: `U` is laid out like
    // `T`, so collecting in place keeps the storage.
    #[inline]
    pub(crate) fn emptied_for<U>(mut self) -> FrameScratch<U> {
        self.clear();
        FrameScratch {
            items: self.items.into_iter().filter_map(|_| None).collect(),
            peak: self.peak,
        }
    }

    #[inline]
    pub(crate) fn note_len(&mut self, len: usize) {
        if self.items.capacity() > min_shrink_cap::<T>() || len > min_shrink_cap::<T>() {
            self.peak.reach(len as u64);
        }
    }

    /// Empties the vector for its next use, noting the length the last use
    /// reached.
    #[inline]
    pub(crate) fn clear(&mut self) {
        if !self.items.is_empty() {
            if self.items.capacity() > min_shrink_cap::<T>() {
                self.peak.reach(self.items.len() as u64);
            }
            self.items.clear();
        }
    }

    /// Ends a frame, emptying the vector after its last use.
    #[inline]
    pub(crate) fn end_frame(&mut self) {
        let cap = self.items.capacity();
        if cap == 0 {
            return;
        }
        let len = self.items.len();
        if len != 0 {
            self.items.clear();
        }
        if cap > min_shrink_cap::<T>() {
            self.end_frame_oversized(len);
        }
    }

    #[cold]
    #[inline(never)]
    fn end_frame_oversized(&mut self, len: usize) {
        if let Some(target) = self
            .peak
            .shrink_target(len, self.items.capacity(), size_of::<T>())
        {
            self.items.shrink_to(target);
        }
    }
}

const MIN_SHRINK_BYTES: usize = 4096;

const fn min_shrink_cap<T>() -> usize {
    if size_of::<T>() == 0 {
        usize::MAX
    } else {
        MIN_SHRINK_BYTES / size_of::<T>()
    }
}

#[inline]
pub(crate) fn note_vec_len<T>(items: &[T], capacity: usize, peak: &mut RecentPeak) {
    if capacity > min_shrink_cap::<T>() {
        peak.reach(items.len() as u64);
    }
}

#[inline]
pub(crate) fn shrink_vec_to_peak<T>(items: &mut Vec<T>, peak: &mut RecentPeak) {
    if items.capacity() > min_shrink_cap::<T>() {
        shrink_oversized_vec(items, peak);
    }
}

#[cold]
#[inline(never)]
fn shrink_oversized_vec<T>(items: &mut Vec<T>, peak: &mut RecentPeak) {
    if let Some(target) = peak.shrink_target(0, items.capacity(), size_of::<T>()) {
        items.shrink_to(target);
    }
}

impl<T> std::ops::Deref for FrameScratch<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.items
    }
}

impl<T> std::ops::DerefMut for FrameScratch<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.items
    }
}

#[cfg(test)]
#[path = "tests/idle_pool_tests.rs"]
mod tests;
