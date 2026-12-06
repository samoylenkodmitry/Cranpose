// Per-frame cache transaction: every cache write a frame produces stages here
// and becomes visible in the persistent caches only after the frame's GPU
// commands submit. Any early return (`?`, retained miss, empty pass, error)
// drops or rolls back the transaction and leaves every persistent cache
// untouched.

#[cfg(target_arch = "wasm32")]
use std::collections::VecDeque;
use std::rc::Rc;

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_render_common::{graph::DrawCommandId, raster_cache::LayerRasterCacheKey};

use super::{
    GpuRenderer, admission_gate::NodeGate, shadow_cache::ShadowSurfaceCacheKey,
    transparent_sources::TransparentInput,
};
use crate::{
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor, WgpuFrameGraphExecutor},
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    retained_pass::{RetainedChunk, RetainedChunkKey},
};

struct StagedLayerInsert {
    key: LayerRasterCacheKey,
    retained: Retained,
    transient: Option<FrameTextureDescriptor>,
}

#[derive(Clone, Copy)]
enum LayerOp {
    Insert(u32),
    Remove,
}

struct StagedShadow {
    key: ShadowSurfaceCacheKey,
    target: Rc<OffscreenTarget>,
    owner: Option<NodeId>,
    pixels: RetainedPixels,
}

enum GateAdmission {
    Node(NodeId, NodeGate),
    Fill(DrawCommandId),
}

// Staged writes for the frame currently being encoded. All Vecs stay empty
// (zero allocation) on frames that only read existing cache entries.
#[derive(Default)]
struct StagedCacheWrites {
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
    fn is_empty(&self) -> bool {
        self.retained_chunks.is_empty()
            && self.layer_ops.is_empty()
            && self.layer_inserts.is_empty()
            && self.layer_removals.is_empty()
            && self.shadow_writes.is_empty()
            && self.window_fill.is_none()
            && self.transparent_texel.is_none()
            && self.transparent_by_size.is_empty()
            && self.solid_texels.is_empty()
            && self.gate_admissions.is_empty()
    }
}

#[derive(Default)]
pub(crate) struct FrameCacheTxn {
    staged: StagedCacheWrites,
    #[cfg(target_arch = "wasm32")]
    pending: VecDeque<PendingFrameTxn>,
}

impl FrameCacheTxn {
    pub(super) fn begin(&mut self) {
        debug_assert!(
            self.staged.is_empty(),
            "previous frame cache transaction must commit or roll back before a new frame"
        );
        self.staged.interim_reads = 0;
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn is_empty(&self) -> bool {
        self.staged.is_empty()
    }

    pub(super) fn interim_reads(&self) -> u64 {
        self.staged.interim_reads
    }

    pub(crate) fn stage_retained_chunk(&mut self, key: RetainedChunkKey, chunk: RetainedChunk) {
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
        self.staged.layer_inserts.push(StagedLayerInsert {
            key,
            retained,
            transient,
        });
        self.staged.layer_ops.push(op);
        self.staged.layer_index.insert(key, op);
    }

    pub(crate) fn stage_layer_remove(&mut self, key: LayerRasterCacheKey) {
        self.staged.layer_removals.push(key);
        self.staged.layer_ops.push(LayerOp::Remove);
        self.staged.layer_index.insert(key, LayerOp::Remove);
    }

    pub(crate) fn stage_node_admission(&mut self, node_id: NodeId, kind: NodeGate) {
        self.staged
            .gate_admissions
            .push(GateAdmission::Node(node_id, kind));
    }

    pub(crate) fn stage_fill_admission(&mut self, command: DrawCommandId) {
        self.staged
            .gate_admissions
            .push(GateAdmission::Fill(command));
    }

    // Looks up `key` among this frame's staged layer writes. Returns `None`
    // when this frame has not written `key`, `Some(Some(retained))` for a
    // staged insert, and `Some(None)` for a staged removal.
    #[inline]
    pub(super) fn staged_layer(&mut self, key: &LayerRasterCacheKey) -> Option<Option<Retained>> {
        if self.staged.layer_index.is_empty() {
            return None;
        }
        match *self.staged.layer_index.get(key)? {
            LayerOp::Insert(index) => {
                let insert = &self.staged.layer_inserts[index as usize];
                if insert.retained.pixels.is_interim() {
                    self.staged.interim_reads += 1;
                }
                Some(Some(insert.retained.clone()))
            }
            LayerOp::Remove => Some(None),
        }
    }

    pub(super) fn stage_shadow_insert(
        &mut self,
        key: ShadowSurfaceCacheKey,
        target: Rc<OffscreenTarget>,
        owner: Option<NodeId>,
        pixels: RetainedPixels,
    ) {
        self.staged.shadow_writes.push(StagedShadow {
            key,
            target,
            owner,
            pixels,
        });
    }

    #[inline]
    pub(super) fn staged_shadow(
        &mut self,
        key: &ShadowSurfaceCacheKey,
    ) -> Option<(Rc<OffscreenTarget>, RetainedPixels)> {
        if self.staged.shadow_writes.is_empty() {
            return None;
        }
        for staged in self.staged.shadow_writes.iter().rev() {
            if &staged.key == key {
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
        self.staged.transparent_by_size.push((key, source));
    }

    pub(super) fn transparent_texel(&self) -> Option<&OffscreenTarget> {
        self.staged.transparent_texel.as_ref()
    }

    pub(super) fn stage_transparent_texel(&mut self, texel: OffscreenTarget) -> &OffscreenTarget {
        self.staged.transparent_texel.insert(texel)
    }
}

// Staged writes awaiting asynchronous browser validation before publication.
#[cfg(target_arch = "wasm32")]
struct PendingFrameTxn {
    check: super::frame_submit::AsyncSubmitCheck,
    staged: StagedCacheWrites,
    landings_at_submit: u64,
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
            self.frame_txn.stage_layer_remove(key);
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
        owner: Option<NodeId>,
    ) -> Option<(Rc<OffscreenTarget>, RetainedPixels)> {
        if let Some(staged) = self.frame_txn.staged_shadow(key) {
            return Some(staged);
        }
        self.shadow_surfaces.get(key, owner)
    }

    // Publishes every write staged by the frame after its GPU submission
    // succeeded.
    pub(super) fn commit_frame_txn(&mut self) {
        if self.frame_txn.staged.is_empty() {
            self.frame_txn.staged.interim_reads = 0;
            return;
        }
        let mut staged = std::mem::take(&mut self.frame_txn.staged);
        self.apply_commit(&mut staged);
        self.frame_txn.staged = staged;
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn defer_frame_txn(&mut self, check: super::frame_submit::AsyncSubmitCheck) {
        let mut staged = std::mem::take(&mut self.frame_txn.staged);
        staged.interim_reads = 0;
        let landings_at_submit = self.pipelines.landings();
        self.frame_txn.pending.push_back(PendingFrameTxn {
            check,
            staged,
            landings_at_submit,
        });
    }

    // Polls browser-validated transactions in submission order, publishing
    // confirmed entries and discarding failed or device-lost ones.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn settle_pending_txns(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        let mut any_committed = false;
        let mut any_failed = false;
        while let Some(front) = self.frame_txn.pending.front_mut() {
            match front.check.poll(&self.device_errors) {
                std::task::Poll::Pending => break,
                std::task::Poll::Ready(true) => {
                    let mut pending = self
                        .frame_txn
                        .pending
                        .pop_front()
                        .expect("front pending transaction exists");
                    if self.pipelines.landings() != pending.landings_at_submit {
                        self.strip_interim_staged(&mut pending.staged, executor);
                    }
                    self.apply_commit(&mut pending.staged);
                    any_committed = true;
                }
                std::task::Poll::Ready(false) => {
                    let mut pending = self
                        .frame_txn
                        .pending
                        .pop_front()
                        .expect("front pending transaction exists");
                    self.apply_rollback(&mut pending.staged, executor);
                    any_failed = true;
                }
            }
        }
        if any_committed {
            for target in self.deferred_offscreen_releases.drain(..) {
                self.effect_renderer.release_offscreen(target);
            }
            for (transient, target) in self.layer_cache.take_released() {
                match transient {
                    Some(descriptor) => executor.return_cached_transient(descriptor, target),
                    None => self.effect_renderer.release_offscreen(target),
                }
            }
        }
        if any_failed {
            self.drop_unsubmitted_frame(false);
            self.release_kept_copy();
        }
    }

    fn apply_commit(&mut self, txn: &mut StagedCacheWrites) {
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
                LayerOp::Remove => {
                    let key = removals.next().expect("staged removal matches op order");
                    self.layer_cache.commit_remove(&key);
                }
            }
        }
        drop(inserts);
        drop(removals);
        self.commit_staged_surfaces(txn);
        txn.interim_reads = 0;
    }

    // Drops interim stand-in surfaces from a confirmed async transaction after
    // a pipeline landing happened in flight so stale pixels never publish.
    #[cfg(target_arch = "wasm32")]
    fn strip_interim_staged(
        &mut self,
        txn: &mut StagedCacheWrites,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        let mut kept_ops = Vec::with_capacity(txn.layer_ops.len());
        let mut kept_inserts = Vec::with_capacity(txn.layer_inserts.len());
        let mut inserts = txn.layer_inserts.drain(..);
        for op in txn.layer_ops.drain(..) {
            match op {
                LayerOp::Insert(_) => {
                    let insert = inserts.next().expect("staged insert matches op order");
                    if insert.retained.pixels.is_interim() {
                        if let Ok(target) = Rc::try_unwrap(insert.retained.texture) {
                            match insert.transient {
                                Some(descriptor) => {
                                    executor.return_cached_transient(descriptor, target);
                                }
                                None => self.effect_renderer.release_offscreen(target),
                            }
                        }
                    } else {
                        let index = u32::try_from(kept_inserts.len())
                            .expect("staged layer inserts fit u32");
                        kept_inserts.push(insert);
                        kept_ops.push(LayerOp::Insert(index));
                    }
                }
                LayerOp::Remove => kept_ops.push(LayerOp::Remove),
            }
        }
        drop(inserts);
        txn.layer_ops = kept_ops;
        txn.layer_inserts = kept_inserts;
        let mut kept_shadows = Vec::with_capacity(txn.shadow_writes.len());
        for staged in txn.shadow_writes.drain(..) {
            if staged.pixels.is_interim() {
                if let Ok(target) = Rc::try_unwrap(staged.target) {
                    self.effect_renderer.release_offscreen(target);
                }
            } else {
                kept_shadows.push(staged);
            }
        }
        txn.shadow_writes = kept_shadows;
    }

    #[inline]
    fn commit_staged_surfaces(&mut self, txn: &mut StagedCacheWrites) {
        for staged in txn.shadow_writes.drain(..) {
            if let Some(replaced) = self.shadow_surfaces.commit_insert(
                staged.key,
                staged.target,
                staged.owner,
                staged.pixels,
            ) && let Ok(target) = Rc::try_unwrap(replaced)
            {
                self.defer_offscreen_release(target);
            }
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
    pub(super) fn rollback_frame_txn(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        if self.frame_txn.staged.is_empty() {
            self.frame_txn.staged.interim_reads = 0;
            return;
        }
        let mut staged = std::mem::take(&mut self.frame_txn.staged);
        self.apply_rollback(&mut staged, executor);
        self.frame_txn.staged = staged;
    }

    fn apply_rollback(
        &mut self,
        txn: &mut StagedCacheWrites,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        txn.retained_chunks.clear();
        txn.layer_ops.clear();
        txn.layer_index.clear();
        txn.layer_removals.clear();
        for insert in txn.layer_inserts.drain(..) {
            if let Ok(target) = Rc::try_unwrap(insert.retained.texture) {
                match insert.transient {
                    Some(descriptor) => executor.return_cached_transient(descriptor, target),
                    None => self.effect_renderer.release_offscreen(target),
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
