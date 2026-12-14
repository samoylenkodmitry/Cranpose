use std::rc::Rc;

use super::FrameTextureDescriptor;
use crate::{
    idle_pool::{IdlePool, RecentPeak},
    offscreen::OffscreenTarget,
};

#[derive(Default)]
pub(crate) struct TransientTexturePool {
    pub(crate) available: IdlePool<PooledTransientTexture>,
    live_bytes: u64,
    peak_live_bytes: u64,
    held_returned_bytes: u64,
    /// The peak bytes of transient textures concurrently live in the busiest
    /// recent frame, plus cached transients returned to the pool.
    working_set: RecentPeak,
    // The sizes the byte budget dropped, and the sizes a frame made again
    // after such a drop: a scene that cycles through more textures than one
    // frame uses, such as an atlas whose packing flips between two sizes,
    // made those again every cycle, so the budget keeps them.
    dropped: IdlePool<FrameTextureDescriptor>,
    cycled: IdlePool<FrameTextureDescriptor>,
    pub(crate) max_bytes: Option<u64>,
    acquires: u32,
    news: u32,
}

pub(crate) struct PooledTransientTexture {
    pub(crate) descriptor: FrameTextureDescriptor,
    target: Rc<OffscreenTarget>,
}

const MAX_RETAINED_TRANSIENT_TEXTURES: usize = 64;

// Notes `size` once in `sizes` as of this frame, which keeps it for
// IDLE_FRAMES.
fn mark_size(sizes: &mut IdlePool<FrameTextureDescriptor>, size: FrameTextureDescriptor) {
    sizes.take(|noted| size.served_by(*noted));
    sizes.put(size, MAX_RETAINED_TRANSIENT_TEXTURES, u64::MAX, |_| 0);
}

impl TransientTexturePool {
    pub(super) fn acquire(
        &mut self,
        device: &wgpu::Device,
        descriptor: FrameTextureDescriptor,
    ) -> Rc<OffscreenTarget> {
        self.acquires = self.acquires.saturating_add(1);
        if let Some(entry) = self
            .available
            .take(|entry| descriptor.served_by(entry.descriptor))
        {
            self.note_live(entry.descriptor.estimated_bytes());
            if self.cycled.iter().any(|size| descriptor.served_by(*size)) {
                mark_size(&mut self.cycled, descriptor);
            }
            return entry.target;
        }

        self.news = self.news.saturating_add(1);
        if let Some(size) = self.dropped.take(|size| descriptor.served_by(*size)) {
            mark_size(&mut self.cycled, size);
        }
        self.note_live(descriptor.estimated_bytes());
        Rc::new(OffscreenTarget::new_labeled(
            device,
            descriptor.format,
            descriptor.width,
            descriptor.height,
            descriptor.label,
        ))
    }

    fn note_live(&mut self, bytes: u64) {
        self.live_bytes = self.live_bytes.saturating_add(bytes);
        self.peak_live_bytes = self.peak_live_bytes.max(self.live_bytes);
        self.working_set.reach(
            self.peak_live_bytes
                .saturating_add(self.held_returned_bytes),
        );
    }

    /// Takes `target` back when nothing else holds it. The request that
    /// acquired it may have been smaller, so the pool records the texture's
    /// own size.
    pub(super) fn release(
        &mut self,
        descriptor: FrameTextureDescriptor,
        target: Rc<OffscreenTarget>,
    ) {
        if Rc::strong_count(&target) != 1 {
            return;
        }
        let descriptor = descriptor.sized_as(&target);
        self.live_bytes = self.live_bytes.saturating_sub(descriptor.estimated_bytes());
        self.put_available(descriptor, target);
    }

    fn put_available(&mut self, descriptor: FrameTextureDescriptor, target: Rc<OffscreenTarget>) {
        let ceiling = self
            .max_bytes
            .unwrap_or(crate::gpu_memory_budget::DEFAULT_BUDGET_BYTES);
        let budget = self.working_set.value().clamp(ceiling / 8, ceiling);
        let (cycled, dropped) = (&self.cycled, &mut self.dropped);
        self.available.put_keeping(
            PooledTransientTexture { descriptor, target },
            (MAX_RETAINED_TRANSIENT_TEXTURES, budget),
            |entry| entry.descriptor.estimated_bytes(),
            |entry| cycled.iter().any(|size| entry.descriptor.served_by(*size)),
            |entry| mark_size(dropped, entry.descriptor),
        );
    }

    /// Takes back a texture that stayed in use through this frame outside
    /// the pool, counting it toward the frame's working set.
    pub(super) fn return_held(
        &mut self,
        descriptor: FrameTextureDescriptor,
        target: Rc<OffscreenTarget>,
    ) {
        if Rc::strong_count(&target) != 1 {
            return;
        }
        let descriptor = descriptor.sized_as(&target);
        self.held_returned_bytes = self
            .held_returned_bytes
            .saturating_add(descriptor.estimated_bytes());
        self.working_set.reach(
            self.peak_live_bytes
                .saturating_add(self.held_returned_bytes),
        );
        self.put_available(descriptor, target);
    }

    pub(super) fn end_frame(&mut self) {
        self.live_bytes = 0;
        self.peak_live_bytes = 0;
        self.held_returned_bytes = 0;
        self.available.end_frame();
        self.dropped.end_frame();
        self.cycled.end_frame();
        self.working_set.end_frame();
    }

    pub(super) fn take_counts(&mut self) -> (u32, u32) {
        (
            std::mem::take(&mut self.acquires),
            std::mem::take(&mut self.news),
        )
    }

    pub(super) fn len(&self) -> usize {
        self.available.len()
    }

    pub(crate) fn estimated_bytes(&self) -> u64 {
        self.available
            .iter()
            .map(|entry| entry.descriptor.estimated_bytes())
            .sum()
    }
}
