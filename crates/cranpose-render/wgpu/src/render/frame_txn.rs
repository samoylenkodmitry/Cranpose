// Per-frame cache transaction: every cache write a frame produces stages here
// and becomes visible in the persistent caches only after the frame's GPU
// commands submit. Any early return (`?`, retained miss, empty pass, error)
// drops or rolls back the transaction and leaves every persistent cache
// untouched.

use std::rc::Rc;
#[cfg(target_arch = "wasm32")]
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_render_common::{graph::DrawCommandId, raster_cache::LayerRasterCacheKey};

use super::{
    GpuRenderer, admission_gate::NodeGate, shadow_cache::ShadowSurfaceCacheKey,
    transparent_sources::TransparentInput,
};
#[cfg(target_arch = "wasm32")]
use crate::device_error_sentry::DeviceErrorSentry;
use crate::{
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor, WgpuFrameGraphExecutor},
    layer_cache::{LayerRemoval, Retained},
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    retained_pass::{RetainedChunk, RetainedChunkKey},
    scene::ShadowOwner,
};

struct StagedLayerInsert {
    key: LayerRasterCacheKey,
    retained: Retained,
    transient: Option<FrameTextureDescriptor>,
}

#[derive(Clone, Copy)]
enum LayerOp {
    Insert(u32),
    Remove(LayerRemoval),
}

struct StagedShadow {
    key: ShadowSurfaceCacheKey,
    target: Rc<OffscreenTarget>,
    owner: Option<ShadowOwner>,
    shared: bool,
    pixels: RetainedPixels,
}

enum GateAdmission {
    Node(NodeId, NodeGate),
    Fill(DrawCommandId),
}

// Staged writes for the frame currently being encoded. All Vecs stay empty
// (zero allocation) on frames that only read existing cache entries, and
// `has_writes` turns the per-frame empty check into one byte test.
#[derive(Default)]
struct StagedCacheWrites {
    has_writes: bool,
    retained_chunks: Vec<(RetainedChunkKey, RetainedChunk)>,
    layer_ops: Vec<LayerOp>,
    layer_index: HashMap<LayerRasterCacheKey, LayerOp>,
    layer_inserts: Vec<StagedLayerInsert>,
    layer_removals: Vec<LayerRasterCacheKey>,
    shadow_writes: Vec<StagedShadow>,
    window_fill: Option<(wgpu::Color, Rc<OffscreenTarget>)>,
    transparent_texel: Option<OffscreenTarget>,
    transparent_by_size: Vec<((u32, u32, TransparentInput), Rc<OffscreenTarget>)>,
    solid_texels: Vec<([u32; 4], Rc<OffscreenTarget>)>,
    gate_admissions: Vec<GateAdmission>,
    interim_reads: u64,
}

impl StagedCacheWrites {
    #[inline]
    fn is_empty(&self) -> bool {
        !self.has_writes
    }

    #[cfg(debug_assertions)]
    fn assert_collections_empty(&self) {
        debug_assert!(
            self.retained_chunks.is_empty()
                && self.layer_ops.is_empty()
                && self.layer_index.is_empty()
                && self.layer_inserts.is_empty()
                && self.layer_removals.is_empty()
                && self.shadow_writes.is_empty()
                && self.window_fill.is_none()
                && self.transparent_texel.is_none()
                && self.transparent_by_size.is_empty()
                && self.solid_texels.is_empty()
                && self.gate_admissions.is_empty(),
            "staged cache collections must be empty when has_writes is false"
        );
    }
}

// Maximum number of asynchronously validated browser submissions retained in
// flight at once. Bounds unvalidated GPU textures outside committed cache
// limits and caps reusable staging slots to a fixed small pool.
#[cfg(target_arch = "wasm32")]
const MAX_PENDING_TXNS: usize = 4;

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettleOutcome {
    Idle,
    NeedsRedraw,
    Failed,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettledSlot {
    Committed,
    RolledBack,
    Failed,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotOutcome {
    Empty,
    Pending,
    Discarded,
    Confirmed,
    Failed,
}

#[cfg(target_arch = "wasm32")]
struct BrowserValidationShared {
    outcomes: [Cell<SlotOutcome>; MAX_PENDING_TXNS],
    settled_ready: Cell<u8>,
    device_errors: Arc<DeviceErrorSentry>,
    waker: RefCell<Option<Rc<dyn Fn()>>>,
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct PendingSlot {
    staged: StagedCacheWrites,
    landings_at_submit: u64,
    uncaptured_before: u64,
    in_use: bool,
    poisoned: bool,
}

#[cfg(target_arch = "wasm32")]
struct BrowserPendingTxns {
    pool: wgpu::SubmitValidationPool,
    slots: Box<[PendingSlot; MAX_PENDING_TXNS]>,
    order: [u8; MAX_PENDING_TXNS],
    head: u8,
    len: u8,
    shared: Rc<BrowserValidationShared>,
}

#[cfg(target_arch = "wasm32")]
impl BrowserPendingTxns {
    fn init(
        device: &wgpu::Device,
        device_errors: &Arc<DeviceErrorSentry>,
        waker: Option<Rc<dyn Fn()>>,
    ) -> Option<Self> {
        let shared = Rc::new(BrowserValidationShared {
            outcomes: std::array::from_fn(|_| Cell::new(SlotOutcome::Empty)),
            settled_ready: Cell::new(0),
            device_errors: Arc::clone(device_errors),
            waker: RefCell::new(waker),
        });
        let callback_shared = Rc::clone(&shared);
        let pool =
            device.create_submit_validation_pool(MAX_PENDING_TXNS, move |slot_id, error| {
                let outcome = match error {
                    Some(error) => {
                        callback_shared.device_errors.record_captured(&error);
                        SlotOutcome::Failed
                    }
                    None => SlotOutcome::Confirmed,
                };
                if let Some(cell) = callback_shared.outcomes.get(slot_id) {
                    match cell.get() {
                        SlotOutcome::Pending => {
                            cell.set(outcome);
                            callback_shared
                                .settled_ready
                                .set(callback_shared.settled_ready.get().saturating_add(1));
                            let waker = callback_shared.waker.borrow().as_ref().map(Rc::clone);
                            if let Some(waker) = waker {
                                waker();
                            }
                        }
                        SlotOutcome::Discarded => {
                            cell.set(SlotOutcome::Empty);
                            let waker = callback_shared.waker.borrow().as_ref().map(Rc::clone);
                            if let Some(waker) = waker {
                                waker();
                            }
                        }
                        _ => {}
                    }
                }
            })?;
        Some(Self {
            pool,
            slots: Box::new(std::array::from_fn(|_| PendingSlot::default())),
            order: [0; MAX_PENDING_TXNS],
            head: 0,
            len: 0,
            shared,
        })
    }

    fn has_free_slot(&self) -> bool {
        usize::from(self.len) < MAX_PENDING_TXNS
            && self.slots.iter().enumerate().any(|(index, slot)| {
                !slot.in_use && self.shared.outcomes[index].get() == SlotOutcome::Empty
            })
    }

    fn acquire_free_slot(&self) -> Option<usize> {
        if usize::from(self.len) >= MAX_PENDING_TXNS {
            return None;
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if !slot.in_use && self.shared.outcomes[index].get() == SlotOutcome::Empty {
                self.shared.outcomes[index].set(SlotOutcome::Pending);
                return Some(index);
            }
        }
        None
    }

    fn push_order(&mut self, slot_id: usize) {
        let tail = (usize::from(self.head) + usize::from(self.len)) % MAX_PENDING_TXNS;
        self.order[tail] = u8::try_from(slot_id).expect("pending slot index fits u8");
        self.len += 1;
    }

    fn front_slot(&self) -> Option<usize> {
        (self.len > 0).then(|| usize::from(self.order[usize::from(self.head)]))
    }

    fn pop_front(&mut self) -> usize {
        let slot_id = usize::from(self.order[usize::from(self.head)]);
        self.head = u8::try_from((usize::from(self.head) + 1) % MAX_PENDING_TXNS)
            .expect("pending ring index fits u8");
        self.len -= 1;
        slot_id
    }

    fn poison_queued(&mut self) {
        for offset in 0..usize::from(self.len) {
            let idx = (usize::from(self.head) + offset) % MAX_PENDING_TXNS;
            let slot_id = usize::from(self.order[idx]);
            self.slots[slot_id].poisoned = true;
        }
    }
}

#[derive(Default)]
pub(crate) struct FrameCacheTxn {
    staged: StagedCacheWrites,
    #[cfg(target_arch = "wasm32")]
    pending: Option<BrowserPendingTxns>,
    #[cfg(target_arch = "wasm32")]
    waker: Option<Rc<dyn Fn()>>,
    #[cfg(target_arch = "wasm32")]
    retry_needed: bool,
    #[cfg(target_arch = "wasm32")]
    deferred_for_slot: bool,
}

impl FrameCacheTxn {
    #[inline]
    pub(super) fn begin(&mut self) {
        debug_assert!(
            self.staged.is_empty(),
            "previous frame cache transaction must commit or roll back before a new frame"
        );
        #[cfg(debug_assertions)]
        self.staged.assert_collections_empty();
        self.staged.interim_reads = 0;
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.staged.is_empty()
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn has_settled_pending(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.shared.settled_ready.get() > 0)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn set_waker(&mut self, waker: Option<Rc<dyn Fn()>>) {
        if let Some(pending) = &self.pending {
            *pending.shared.waker.borrow_mut() = waker.as_ref().map(Rc::clone);
        }
        self.waker = waker;
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn retry_needed(&self) -> bool {
        self.retry_needed
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn clear_retry_needed(&mut self) {
        self.retry_needed = false;
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn is_pending_full(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| !pending.has_free_slot())
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn note_deferred_for_slot(&mut self) {
        self.deferred_for_slot = true;
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn clear_deferred_for_slot(&mut self) {
        self.deferred_for_slot = false;
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn is_deferred_for_slot(&self) -> bool {
        self.deferred_for_slot
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn deferred_ready_to_draw(&self) -> bool {
        self.deferred_for_slot && !self.is_pending_full()
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn validation_pool(&self) -> Option<&wgpu::SubmitValidationPool> {
        self.pending.as_ref().map(|pending| &pending.pool)
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn acquire_pending_slot(
        &mut self,
        device: &wgpu::Device,
        device_errors: &Arc<DeviceErrorSentry>,
    ) -> Option<usize> {
        if self.pending.is_none() {
            self.pending =
                BrowserPendingTxns::init(device, device_errors, self.waker.as_ref().map(Rc::clone));
        }
        self.pending.as_ref()?.acquire_free_slot()
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn release_unused_slot(&self, slot_id: usize) {
        if let Some(pending) = &self.pending
            && pending.shared.outcomes[slot_id].get() == SlotOutcome::Pending
        {
            pending.shared.outcomes[slot_id].set(SlotOutcome::Empty);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn abandon_in_flight_slot(&self, slot_id: usize) {
        let Some(pending) = &self.pending else {
            return;
        };
        let cell = &pending.shared.outcomes[slot_id];
        match cell.get() {
            SlotOutcome::Pending => cell.set(SlotOutcome::Discarded),
            SlotOutcome::Confirmed | SlotOutcome::Failed => {
                pending
                    .shared
                    .settled_ready
                    .set(pending.shared.settled_ready.get().saturating_sub(1));
                cell.set(SlotOutcome::Empty);
            }
            SlotOutcome::Empty | SlotOutcome::Discarded => {}
        }
    }

    #[inline]
    pub(super) fn interim_reads(&self) -> u64 {
        self.staged.interim_reads
    }

    pub(crate) fn stage_retained_chunk(&mut self, key: RetainedChunkKey, chunk: RetainedChunk) {
        self.staged.has_writes = true;
        self.staged.retained_chunks.push((key, chunk));
    }

    pub(crate) fn stage_layer_insert(
        &mut self,
        key: LayerRasterCacheKey,
        retained: Retained,
        transient: Option<FrameTextureDescriptor>,
    ) {
        let index =
            u32::try_from(self.staged.layer_inserts.len()).expect("staged layer inserts fit u32");
        let op = LayerOp::Insert(index);
        self.staged.has_writes = true;
        self.staged.layer_inserts.push(StagedLayerInsert {
            key,
            retained,
            transient,
        });
        self.staged.layer_ops.push(op);
        self.staged.layer_index.insert(key, op);
    }

    pub(crate) fn stage_layer_remove(&mut self, key: LayerRasterCacheKey, removal: LayerRemoval) {
        self.staged.has_writes = true;
        self.staged.layer_removals.push(key);
        let op = LayerOp::Remove(removal);
        self.staged.layer_ops.push(op);
        self.staged.layer_index.insert(key, op);
    }

    pub(crate) fn stage_node_admission(&mut self, node_id: NodeId, kind: NodeGate) {
        self.staged.has_writes = true;
        self.staged
            .gate_admissions
            .push(GateAdmission::Node(node_id, kind));
    }

    pub(crate) fn stage_fill_admission(&mut self, command: DrawCommandId) {
        self.staged.has_writes = true;
        self.staged
            .gate_admissions
            .push(GateAdmission::Fill(command));
    }

    // Looks up `key` among this frame's staged layer writes. Returns `None`
    // when this frame has not written `key`, `Some(Some(retained))` for a
    // staged insert, and `Some(None)` for a staged removal.
    #[inline]
    pub(super) fn staged_layer(&mut self, key: &LayerRasterCacheKey) -> Option<Option<&Retained>> {
        if self.staged.layer_index.is_empty() {
            return None;
        }
        match *self.staged.layer_index.get(key)? {
            LayerOp::Insert(index) => {
                let insert = &self.staged.layer_inserts[index as usize];
                if insert.retained.pixels.is_interim() {
                    self.staged.interim_reads += 1;
                }
                Some(Some(&insert.retained))
            }
            LayerOp::Remove(_) => Some(None),
        }
    }

    pub(super) fn stage_shadow_insert(
        &mut self,
        key: ShadowSurfaceCacheKey,
        target: Rc<OffscreenTarget>,
        owner: Option<ShadowOwner>,
        pixels: RetainedPixels,
    ) {
        self.staged.has_writes = true;
        self.staged.shadow_writes.push(StagedShadow {
            key,
            target,
            owner,
            shared: false,
            pixels,
        });
    }

    #[inline]
    pub(super) fn staged_shadow(
        &mut self,
        key: &ShadowSurfaceCacheKey,
        owner: Option<ShadowOwner>,
    ) -> Option<(Rc<OffscreenTarget>, RetainedPixels)> {
        if self.staged.shadow_writes.is_empty() {
            return None;
        }
        let reader_node = owner.map(super::shadow_cache::owner_node);
        for staged in self.staged.shadow_writes.iter_mut().rev() {
            if &staged.key == key {
                if staged.owner.map(super::shadow_cache::owner_node) != reader_node {
                    staged.shared = true;
                }
                if staged.pixels.is_interim() {
                    self.staged.interim_reads += 1;
                }
                return Some((Rc::clone(&staged.target), staged.pixels.clone()));
            }
        }
        None
    }

    pub(super) fn staged_solid_texel(&self, key: [u32; 4]) -> Option<Rc<OffscreenTarget>> {
        if self.staged.solid_texels.is_empty() {
            return None;
        }
        self.staged
            .solid_texels
            .iter()
            .rev()
            .find(|(cached, _)| *cached == key)
            .map(|(_, texel)| Rc::clone(texel))
    }

    pub(super) fn stage_solid_texel(&mut self, key: [u32; 4], texel: Rc<OffscreenTarget>) {
        self.staged.has_writes = true;
        self.staged.solid_texels.push((key, texel));
    }

    pub(super) fn staged_transparent_source(
        &self,
        key: (u32, u32, TransparentInput),
    ) -> Option<Rc<OffscreenTarget>> {
        if self.staged.transparent_by_size.is_empty() {
            return None;
        }
        self.staged
            .transparent_by_size
            .iter()
            .rev()
            .find(|(cached, _)| *cached == key)
            .map(|(_, source)| Rc::clone(source))
    }

    pub(super) fn stage_transparent_source(
        &mut self,
        key: (u32, u32, TransparentInput),
        source: Rc<OffscreenTarget>,
    ) {
        self.staged.has_writes = true;
        self.staged.transparent_by_size.push((key, source));
    }

    pub(super) fn transparent_texel(&self) -> Option<&OffscreenTarget> {
        self.staged.transparent_texel.as_ref()
    }

    pub(super) fn stage_transparent_texel(&mut self, texel: OffscreenTarget) -> &OffscreenTarget {
        self.staged.has_writes = true;
        self.staged.transparent_texel.insert(texel)
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "frame cache transaction lives in its file"
)]
impl GpuRenderer {
    pub(crate) fn stage_layer_insert(
        &mut self,
        key: LayerRasterCacheKey,
        retained: Retained,
        transient: Option<FrameTextureDescriptor>,
    ) -> bool {
        if !self
            .layer_cache
            .fits(retained.texture.width, retained.texture.height)
        {
            return false;
        }
        self.frame_txn.stage_layer_insert(key, retained, transient);
        true
    }

    // Stages removal of `key` only when it lives in this frame's staged layer
    // writes or the committed layer cache, keeping `layer_ops` empty on frames
    // where uncached animating nodes supersede.
    #[inline]
    pub(crate) fn stage_layer_remove(&mut self, key: LayerRasterCacheKey) {
        if (!self.frame_txn.staged.layer_index.is_empty()
            && self.frame_txn.staged.layer_index.contains_key(&key))
            || self.layer_cache.contains(&key)
        {
            self.frame_txn.stage_layer_remove(key, LayerRemoval::Pool);
        }
    }

    pub(crate) fn window_fill_source<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        color: wgpu::Color,
    ) -> Rc<OffscreenTarget> {
        if let Some((filled, source)) = self
            .frame_txn
            .staged
            .window_fill
            .as_ref()
            .or(self.window_fill.as_ref())
            && *filled == color
        {
            return Rc::clone(source);
        }
        let source = Rc::new(self.acquire_retained_surface(1, 1));
        self.clear_target(recorder, &source.view, wgpu::LoadOp::Clear(color));
        self.frame_txn.staged.has_writes = true;
        if let Some((_, previous)) = self
            .frame_txn
            .staged
            .window_fill
            .replace((color, Rc::clone(&source)))
            && let Ok(target) = Rc::try_unwrap(previous)
        {
            self.defer_offscreen_release(target);
        }
        source
    }

    pub(super) fn cached_shadow(
        &mut self,
        key: &ShadowSurfaceCacheKey,
        owner: Option<ShadowOwner>,
    ) -> Option<(Rc<OffscreenTarget>, RetainedPixels)> {
        if let Some(staged) = self.frame_txn.staged_shadow(key, owner) {
            return Some(staged);
        }
        self.shadow_surfaces.get(key, owner)
    }

    // Publishes every write staged by the frame after its GPU submission
    // succeeded. A frame with none still lets go of the shadow surfaces an
    // earlier frame set aside, as one with writes does in `apply_commit`.
    #[inline]
    pub(super) fn commit_frame_txn(&mut self) {
        if !self.frame_txn.staged.has_writes {
            self.shadow_surfaces
                .release_old_spares(&mut self.deferred_offscreen_releases);
            return;
        }
        self.commit_frame_txn_slow();
    }

    #[inline(never)]
    fn commit_frame_txn_slow(&mut self) {
        let mut staged = std::mem::take(&mut self.frame_txn.staged);
        self.apply_commit(&mut staged);
        self.frame_txn.staged = staged;
    }

    // Moves the current frame's staged writes into reusable pending slot
    // `slot_id` by swapping storage with zero per-frame collection allocation.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn defer_frame_txn_into(&mut self, slot_id: usize, uncaptured_before: u64) {
        let landings_at_submit = self.pipelines.landings();
        let pending = self
            .frame_txn
            .pending
            .as_mut()
            .expect("pending pool initialized before acquiring slot");
        let slot = &mut pending.slots[slot_id];
        std::mem::swap(&mut self.frame_txn.staged, &mut slot.staged);
        slot.staged.interim_reads = 0;
        slot.landings_at_submit = landings_at_submit;
        slot.uncaptured_before = uncaptured_before;
        slot.in_use = true;
        slot.poisoned = false;
        self.frame_txn.staged.has_writes = false;
        self.frame_txn.staged.interim_reads = 0;
        pending.push_order(slot_id);
    }

    // Settles browser-validated transactions in strict FIFO order, recycling
    // every slot's staging storage in place. Reports failure (which invalidates
    // kept frame state), a freed slot for a deferred frame, or idle.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn settle_pending_txns(
        &mut self,
        executor: &mut WgpuFrameGraphExecutor,
    ) -> SettleOutcome {
        let Some(mut pending) = self.frame_txn.pending.take() else {
            return SettleOutcome::Idle;
        };
        let mut any_committed = false;
        let mut any_failed = false;
        let device_lost = self.device_errors.lost();
        while let Some(slot_id) = pending.front_slot() {
            let outcome = pending.shared.outcomes[slot_id].get();
            match outcome {
                SlotOutcome::Pending if !device_lost => break,
                SlotOutcome::Confirmed | SlotOutcome::Failed | SlotOutcome::Pending => {
                    match self.settle_pending_slot(&mut pending, slot_id, outcome, executor) {
                        SettledSlot::Committed => any_committed = true,
                        SettledSlot::Failed => any_failed = true,
                        SettledSlot::RolledBack => {}
                    }
                }
                SlotOutcome::Empty | SlotOutcome::Discarded => {
                    let _ = pending.pop_front();
                }
            }
        }
        let deferred_ready = self.frame_txn.deferred_for_slot && pending.has_free_slot();
        self.frame_txn.pending = Some(pending);
        if any_committed {
            self.release_committed_offscreen(executor);
        }
        if any_failed {
            self.drop_unsubmitted_frame(false);
            self.drop_painting();
            self.invalidate_kept_damage();
            self.frame_txn.retry_needed = true;
            return SettleOutcome::Failed;
        }
        if deferred_ready {
            SettleOutcome::NeedsRedraw
        } else {
            SettleOutcome::Idle
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn release_committed_offscreen(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        for target in self.deferred_offscreen_releases.drain(..) {
            self.effect_renderer.release_offscreen(target);
        }
        self.return_released_layer_targets(executor);
    }

    #[cfg(target_arch = "wasm32")]
    fn settle_pending_slot(
        &mut self,
        pending: &mut BrowserPendingTxns,
        slot_id: usize,
        outcome: SlotOutcome,
        executor: &mut WgpuFrameGraphExecutor,
    ) -> SettledSlot {
        let _ = pending.pop_front();
        if outcome != SlotOutcome::Pending {
            pending
                .shared
                .settled_ready
                .set(pending.shared.settled_ready.get().saturating_sub(1));
        }
        let slot = &mut pending.slots[slot_id];
        let slot_failed = outcome != SlotOutcome::Confirmed
            || self.device_errors.lost()
            || self.device_errors.uncaptured_error_count() != slot.uncaptured_before;
        let result = if !slot_failed && !slot.poisoned {
            if self.pipelines.landings() != slot.landings_at_submit {
                self.strip_interim_staged(&mut slot.staged, executor);
            }
            self.apply_commit(&mut slot.staged);
            SettledSlot::Committed
        } else {
            self.apply_rollback(&mut slot.staged, executor);
            if slot_failed {
                SettledSlot::Failed
            } else {
                SettledSlot::RolledBack
            }
        };
        slot.in_use = false;
        slot.poisoned = false;
        if result == SettledSlot::Failed {
            pending.poison_queued();
        }
        pending.shared.outcomes[slot_id].set(if outcome == SlotOutcome::Pending {
            SlotOutcome::Discarded
        } else {
            SlotOutcome::Empty
        });
        result
    }

    fn apply_commit(&mut self, txn: &mut StagedCacheWrites) {
        txn.has_writes = false;
        txn.layer_index.clear();
        for (key, chunk) in txn.retained_chunks.drain(..) {
            self.retained_chunks.commit_insert(key, chunk);
        }
        let mut inserts = txn.layer_inserts.drain(..);
        let mut removals = txn.layer_removals.drain(..);
        for op in txn.layer_ops.drain(..) {
            match op {
                LayerOp::Insert(_) => {
                    let insert = inserts.next().expect("staged insert matches op order");
                    self.layer_cache
                        .commit_insert(insert.key, insert.retained, insert.transient);
                }
                LayerOp::Remove(removal) => {
                    let key = removals.next().expect("staged removal matches op order");
                    self.layer_cache.commit_remove_as(&key, removal);
                }
            }
        }
        drop(inserts);
        drop(removals);
        self.commit_staged_surfaces(txn);
        txn.interim_reads = 0;
    }

    // Drops interim stand-in surfaces in one linear pass from a confirmed async
    // transaction after a pipeline landing happened in flight, keeping relative
    // order and existing vector capacities intact without allocating.
    #[cfg(target_arch = "wasm32")]
    fn strip_interim_staged(
        &mut self,
        txn: &mut StagedCacheWrites,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        let mut read_insert = 0usize;
        let mut write_insert = 0usize;
        let mut write_op = 0usize;
        for read_op in 0..txn.layer_ops.len() {
            match txn.layer_ops[read_op] {
                LayerOp::Insert(_) => {
                    if !txn.layer_inserts[read_insert].retained.pixels.is_interim() {
                        if write_insert != read_insert {
                            txn.layer_inserts.swap(write_insert, read_insert);
                        }
                        txn.layer_ops[write_op] = LayerOp::Insert(
                            u32::try_from(write_insert).expect("staged layer inserts fit u32"),
                        );
                        write_insert += 1;
                        write_op += 1;
                    }
                    read_insert += 1;
                }
                op @ LayerOp::Remove(_) => {
                    txn.layer_ops[write_op] = op;
                    write_op += 1;
                }
            }
        }
        txn.layer_ops.truncate(write_op);
        for removed in txn.layer_inserts.drain(write_insert..) {
            if let Ok(target) = Rc::try_unwrap(removed.retained.texture) {
                match removed.transient {
                    Some(descriptor) => executor.return_cached_transient(descriptor, target),
                    None => self.effect_renderer.release_offscreen(target),
                }
            }
        }
        let mut write_shadow = 0usize;
        for read_shadow in 0..txn.shadow_writes.len() {
            if !txn.shadow_writes[read_shadow].pixels.is_interim() {
                if write_shadow != read_shadow {
                    txn.shadow_writes.swap(write_shadow, read_shadow);
                }
                write_shadow += 1;
            }
        }
        for removed in txn.shadow_writes.drain(write_shadow..) {
            if let Ok(target) = Rc::try_unwrap(removed.target) {
                self.effect_renderer.release_offscreen(target);
            }
        }
    }

    #[inline]
    fn commit_staged_surfaces(&mut self, txn: &mut StagedCacheWrites) {
        self.shadow_surfaces
            .release_old_spares(&mut self.deferred_offscreen_releases);
        for staged in txn.shadow_writes.drain(..) {
            let sole_owner = (!staged.shared)
                .then(|| staged.owner.map(super::shadow_cache::owner_node))
                .flatten();
            self.shadow_surfaces.commit_insert(
                staged.key,
                staged.target,
                staged.owner,
                sole_owner,
                staged.pixels,
            );
        }
        if let Some(fill) = txn.window_fill.take()
            && let Some((_, previous)) = self.window_fill.replace(fill)
            && let Ok(target) = Rc::try_unwrap(previous)
        {
            self.defer_offscreen_release(target);
        }
        if let Some(texel) = txn.transparent_texel.take()
            && let Some(previous) = self.transparent_sources.commit_texel(texel)
        {
            self.defer_offscreen_release(previous);
        }
        for (key, source) in txn.transparent_by_size.drain(..) {
            self.transparent_sources.commit_transparent_source(
                key,
                source,
                &mut self.deferred_offscreen_releases,
            );
        }
        for (key, texel) in txn.solid_texels.drain(..) {
            self.transparent_sources.commit_solid_texel(
                key,
                texel,
                &mut self.deferred_offscreen_releases,
            );
        }
        for admission in txn.gate_admissions.drain(..) {
            match admission {
                GateAdmission::Node(node_id, kind) => {
                    if let Some(gate) = self.gates.node(node_id, kind) {
                        gate.admitted();
                    }
                }
                GateAdmission::Fill(command) => {
                    if let Some(gate) = self.gates.fills.get_mut(&command) {
                        gate.admitted();
                    }
                }
            }
        }
    }

    // Drops every staged write of an unsubmitted frame and returns its
    // unsubmitted offscreen textures to their pools without touching any
    // persistent cache.
    #[inline]
    pub(super) fn rollback_frame_txn(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        if !self.frame_txn.staged.has_writes {
            return;
        }
        self.rollback_frame_txn_slow(executor);
    }

    #[inline(never)]
    fn rollback_frame_txn_slow(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        let mut staged = std::mem::take(&mut self.frame_txn.staged);
        self.apply_rollback(&mut staged, executor);
        self.frame_txn.staged = staged;
    }

    fn apply_rollback(
        &mut self,
        txn: &mut StagedCacheWrites,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        txn.has_writes = false;
        txn.retained_chunks.clear();
        txn.layer_ops.clear();
        txn.layer_index.clear();
        txn.layer_removals.clear();
        for insert in txn.layer_inserts.drain(..) {
            if Rc::strong_count(&insert.retained.texture) == 1 {
                match insert.transient {
                    Some(descriptor) => {
                        executor.return_cached_transient(descriptor, insert.retained.texture);
                    }
                    None => {
                        if let Some(target) = Rc::into_inner(insert.retained.texture) {
                            self.effect_renderer.release_offscreen(target);
                        }
                    }
                }
            }
        }
        for staged in txn.shadow_writes.drain(..) {
            if let Ok(target) = Rc::try_unwrap(staged.target) {
                self.effect_renderer.release_offscreen(target);
            }
        }
        if let Some((_, source)) = txn.window_fill.take()
            && let Ok(target) = Rc::try_unwrap(source)
        {
            self.effect_renderer.release_offscreen(target);
        }
        if let Some(texel) = txn.transparent_texel.take() {
            self.effect_renderer.release_offscreen(texel);
        }
        for ((_, _, input), source) in txn.transparent_by_size.drain(..) {
            if input == TransparentInput::Sized
                && let Ok(target) = Rc::try_unwrap(source)
            {
                self.effect_renderer.release_offscreen(target);
            }
        }
        for (_, texel) in txn.solid_texels.drain(..) {
            if let Ok(target) = Rc::try_unwrap(texel) {
                self.effect_renderer.release_offscreen(target);
            }
        }
        txn.gate_admissions.clear();
        txn.interim_reads = 0;
    }
}
