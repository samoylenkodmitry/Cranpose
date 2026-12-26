use cranpose_core::{MemoryApplier, NodeId};
use cranpose_render_common::{
    Renderer, RendererCapabilities, scene_store::OverlayLayer, text_fonts::TextFonts,
};
use cranpose_ui_graphics::Size;
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

use crate::{
    HeldFramePacket, PresentBackend, PresentOutcome, Scene, SyncPresenter, WgpuRenderer,
    WgpuRendererError, frame, frame_packet::RenderReturns, render::FrameOutput,
};

/// Gives `app_context` the fonts its text lays out with.
fn install_text_fonts(app_context: &cranpose_ui::AppContext, fonts: &TextFonts) {
    app_context.set_text_fonts(fonts.resolver());
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "memory-pressure trimming alongside Renderer impl"
)]
impl WgpuRenderer {
    /// Returns the shared GPU texture retention budget across the layer cache,
    /// offscreen pool and transient texture pool.
    pub fn memory_budget(&self) -> crate::GpuMemoryBudget {
        self.frontend.memory_budget
    }

    /// Sets the shared GPU texture retention budget and trims pooled textures
    /// and cached layers immediately to stay within it.
    pub fn set_memory_budget(&mut self, budget: crate::GpuMemoryBudget) {
        self.frontend.memory_budget = budget;
        match &mut self.backend {
            PresentBackend::Sync(sync) => {
                let sync = &mut **sync;
                sync.renderer
                    .set_memory_budget(budget, &mut sync.submit.executor);
            }
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                let _: bool = handle.send_control(
                    crate::present_runtime::PresentControl::SetMemoryBudget(budget),
                );
            }
            PresentBackend::None => {}
        }
    }

    fn prune_unmounted_nodes(&mut self, applier: &MemoryApplier) {
        self.frontend.unmounted_nodes.clear();
        self.frontend.scene.take_unmounted_layers(
            |id| applier.get_ref(id).is_ok(),
            &mut self.frontend.unmounted_nodes,
        );
        if self.frontend.unmounted_nodes.is_empty() {
            return;
        }
        self.remove_unmounted_nodes();
    }

    #[inline(never)]
    fn remove_unmounted_nodes(&mut self) {
        match &mut self.backend {
            PresentBackend::Sync(sync) => {
                let sync = &mut **sync;
                sync.renderer
                    .remove_nodes(&self.frontend.unmounted_nodes, &mut sync.submit.executor);
                self.frontend.unmounted_nodes.clear();
            }
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                let removed = std::mem::take(&mut self.frontend.unmounted_nodes);
                let _: bool = handle
                    .send_control(crate::present_runtime::PresentControl::RemoveNodes(removed));
            }
            PresentBackend::None => {
                self.frontend.unmounted_nodes.clear();
            }
        }
    }

    /// Releases idle GPU caches on hide or OS memory warnings.
    pub fn release_idle_memory(&mut self, all: bool) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.release_idle_memory(all);
            self.frontend.forget_held();
        }
    }

    /// Loads previously persisted `CKP2` kept-pixel outputs (for example from
    /// browser IndexedDB) ahead of Frame 0 so offscreen shader layers upload
    /// their pixels without recompiling or re-running their shaders.
    #[cfg(target_arch = "wasm32")]
    pub fn load_kept_pixels(&mut self, bytes: &[u8]) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.layer_cache.disk.load_blob(bytes);
        }
    }

    /// Exports an updated `CKP2` kept-pixel snapshot once newly read-back
    /// offscreen shader outputs have settled, for persisting into browser
    /// storage.
    #[cfg(target_arch = "wasm32")]
    pub fn take_kept_pixels_snapshot(&mut self) -> Option<Vec<u8>> {
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return None;
        };
        sync.renderer.layer_cache.disk.take_snapshot()
    }

    /// Registers a callback invoked on the browser event loop as soon as an
    /// asynchronously validated WebGPU frame submission settles, so idle pages
    /// settle pending cache writes and schedule a recovery redraw on failure.
    #[cfg(target_arch = "wasm32")]
    pub fn set_submit_settled_waker(&mut self, waker: impl Fn() + 'static) {
        let waker: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(waker);
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer
                .frame_txn
                .set_waker(Some(std::rc::Rc::clone(&waker)));
        }
        self.on_submit_settled = Some(waker);
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn settle_ready_pending(&mut self) {
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return;
        };
        let sync = &mut **sync;
        if sync.renderer.frame_txn.has_settled_pending()
            && sync.renderer.settle_pending_txns(&mut sync.submit.executor)
                == crate::render::frame_txn::SettleOutcome::Failed
        {
            self.frontend.forget_held();
        }
    }

    /// Settles every asynchronously validated browser submission whose result
    /// has arrived. Returns `true` when the host should schedule a redraw:
    /// either a submission failed and invalidated kept frame state, or a slot
    /// freed after a frame was deferred while the validation queue was full.
    #[cfg(target_arch = "wasm32")]
    pub fn settle_pending_submits(&mut self) -> bool {
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return false;
        };
        let sync = &mut **sync;
        match sync.renderer.settle_pending_txns(&mut sync.submit.executor) {
            crate::render::frame_txn::SettleOutcome::Idle => false,
            crate::render::frame_txn::SettleOutcome::NeedsRedraw => true,
            crate::render::frame_txn::SettleOutcome::Failed => {
                self.frontend.forget_held();
                true
            }
        }
    }

    /// Settles any completed browser submit validations and checks whether the
    /// asynchronous submit validation queue is still full. When full, records
    /// that a frame is waiting for a free slot and returns `true` so the host
    /// skips acquiring a surface texture until settlement wakes a redraw.
    #[cfg(target_arch = "wasm32")]
    pub fn defer_frame_if_submit_queue_full(&mut self) -> bool {
        self.settle_ready_pending();
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return false;
        };
        if sync.submit.validates_asynchronously() && sync.renderer.frame_txn.is_pending_full() {
            sync.renderer.frame_txn.note_deferred_for_slot();
            true
        } else {
            false
        }
    }

    /// Waits up to `timeout` for queued background pipeline compiles to finish
    /// or abort, returning whether none remains queued or active.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    pub fn wait_for_background_pipelines(&self, timeout: std::time::Duration) -> bool {
        self.service_pending_background_work();
        self.backend.wait_for_background_pipelines(timeout)
    }

    /// Returns whether `embedded` already covers every first-screen pipeline in
    /// `recorded` for `backend` and `viewport`.
    pub fn first_screen_pipelines_covered(
        embedded: &[u8],
        recorded: &[u8],
        backend: wgpu::Backend,
        viewport: (u32, u32),
    ) -> bool {
        crate::pipeline_records::first_screen_covered(embedded, recorded, backend, viewport)
    }

    /// Merges one encoded first-screen pipeline set into `existing`.
    ///
    /// Replaces any prior section with the same backend and viewport size.
    /// Drops sections written for an older key layout and keeps at most four viewports.
    pub fn merge_first_screen_pipelines(existing: &[u8], updated: &[u8]) -> Vec<u8> {
        crate::pipeline_records::upsert_first_screen(
            existing,
            updated,
            crate::pipeline_records::MAX_FIRST_SCREEN_VIEWPORTS,
        )
    }

    /// Returns encoded pipelines drawn after the first screen, merged onto `existing`.
    ///
    /// Returns `None` before the first screen ends or when no later pipelines exist.
    pub fn visited_pipelines(&self, existing: &[u8]) -> Option<Vec<u8>> {
        self.sync_gpu_renderer()
            .and_then(|renderer| renderer.pipelines.visited_pipelines(existing))
    }

    /// Returns a counter that advances each time a newly drawn pipeline is recorded.
    pub fn pipeline_record_revision(&self) -> u64 {
        self.sync_gpu_renderer()
            .map_or(0, |renderer| renderer.pipelines.pipeline_record_revision())
    }

    /// Queues recorded post-first-screen pipelines on the warm-up lane.
    ///
    /// Records from a different backend or key layout are ignored.
    pub fn warm_visited_pipelines(&mut self, records: &[u8]) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.warm_visited(records);
        }
    }

    /// Return a producer-built packet without presenting it, exercising the
    /// bounded scene-storage recycler and damage back-off offline.
    #[doc(hidden)]
    pub fn return_held_packet_for_tests(&mut self, packet: HeldFramePacket) {
        self.frontend
            .apply_returns(RenderReturns::drawn_in_place(packet.0));
    }

    #[doc(hidden)]
    pub fn render_held_packet_for_tests(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        packet: HeldFramePacket,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let SyncPresenter {
            renderer: gpu_renderer,
            submit,
        } = self.backend.sync_mut()?;
        let mut returns = RenderReturns::default();
        let result = gpu_renderer.render(
            submit,
            (width, height),
            packet.0,
            self.surface_epoch,
            &mut returns,
            FrameOutput::display(texture, view, frame::ImageContent::Untracked),
        );
        let outcome = returns.outcome;
        self.frontend.apply_returns(returns);
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        result.map_err(WgpuRendererError::Wgpu)?;
        Ok(outcome)
    }
}

impl Renderer for WgpuRenderer {
    type Scene = Scene;
    type Error = WgpuRendererError;

    fn capabilities(&self) -> RendererCapabilities {
        RendererCapabilities::GPU
    }

    fn flush_pending_recorded_shaders(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.flush_pending_recorded_shaders();
        }
    }

    fn attach_app_context_services(&mut self, app_context: &cranpose_ui::AppContext) {
        crate::precompiled_shaders::register_bundled_metal_archives();
        install_text_fonts(app_context, &self.frontend.text_fonts);
        self.frontend.app_context = Some(app_context.downgrade());
    }

    #[cfg(feature = "installed-fonts")]
    fn apply_installed_fonts(&mut self, app_context: &cranpose_ui::AppContext) {
        let Some(fonts) = self.frontend.text_fonts.with_installed_faces() else {
            return;
        };
        let attached = self
            .frontend
            .app_context
            .as_ref()
            .and_then(std::rc::Weak::upgrade)
            .is_some_and(|attached| std::ptr::eq(&*attached, app_context));
        if attached {
            install_text_fonts(app_context, &fonts);
        }
        self.frontend.text_fonts = fonts;
    }

    fn trim(&mut self) {
        self.frontend.trim();
        #[cfg(not(target_arch = "wasm32"))]
        self.backend.release_idle_compiler();
    }

    fn set_root_scale(&mut self, scale: f32) {
        self.frontend.root_scale = scale;
    }

    fn scene(&self) -> &Self::Scene {
        &self.frontend.scene
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        &mut self.frontend.scene
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        _viewport: Size,
    ) -> Result<(), Self::Error> {
        self.frontend.clear_fps_overlay();
        self.frontend.scene.rebuild_from_applier(applier, root);
        self.prune_unmounted_nodes(applier);
        Ok(())
    }

    fn update_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        _viewport: Size,
        updates: cranpose_render_common::SceneUpdates<'_>,
    ) -> Result<(), Self::Error> {
        if updates.is_empty() {
            self.frontend.clear_fps_overlay();
        }
        let applied = self
            .frontend
            .scene
            .update_from_applier(applier, root, updates);
        if !applied
            || updates
                .iter()
                .any(|(_, kind)| matches!(kind, cranpose_render_common::NodeUpdate::Content))
        {
            self.prune_unmounted_nodes(applier);
        }
        Ok(())
    }

    fn draw_dev_overlay(&mut self, overlay: &cranpose_ui::PreparedTextLayout, viewport: Size) {
        const DEV_OVERLAY_NODE_ID: NodeId = NodeId(usize::MAX);
        let key =
            cranpose_render_common::dev_overlay::DevOverlayKey::new(overlay.text.text(), viewport);
        if self.frontend.dev_overlay.root().is_some()
            && self.frontend.dev_overlay_cache.as_ref() == Some(&key)
        {
            return;
        }
        self.frontend.fps_overlay = Some(cranpose_render_common::dev_overlay::build_fps_overlay(
            overlay,
            viewport,
            DEV_OVERLAY_NODE_ID,
        ));
        self.frontend.dev_overlay_cache = Some(key);
        self.frontend.show_dev_overlay();
    }

    fn note_held_still(&mut self) {
        self.frontend.held_still = true;
    }

    fn note_pointer_held(&mut self) {
        self.frontend.pointer_held = true;
    }

    #[cfg(target_arch = "wasm32")]
    fn end_unchanged_frame(&mut self) {
        use crate::frame_packet::SceneMotion;

        let scene_motion = if std::mem::take(&mut self.frontend.pointer_held) {
            SceneMotion::Held
        } else {
            SceneMotion::Moving
        };
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return;
        };
        let renderer = &sync.renderer;
        renderer.pipelines.compiler.end_unchanged_frame(
            scene_motion,
            &renderer.device,
            &renderer.queue,
        );
    }

    #[cfg(target_arch = "wasm32")]
    fn build_while_idle(&mut self, deadline: Instant) -> bool {
        self.settle_ready_pending();
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return false;
        };
        let renderer = &mut sync.renderer;
        if renderer
            .pipelines
            .compiler
            .build_while_idle(&renderer.device, &renderer.queue, deadline)
        {
            return true;
        }
        if !renderer.device.compiles_in_background()
            && renderer.pipelines.shape_pipelines.build_next_wanted()
        {
            return true;
        }
        false
    }

    fn set_inspector_overlay(&mut self, overlay: Option<OverlayLayer>) {
        self.frontend.inspector_overlay = overlay;
        self.frontend.show_dev_overlay();
    }

    #[cfg(feature = "layer-tree")]
    fn set_overlay_tree(&mut self, overlay: Option<cranpose_render_common::graph::LayerNode>) {
        self.frontend.describe_overlay_tree(overlay);
    }

    fn needs_frame_warmup(&self) -> bool {
        match &self.backend {
            PresentBackend::Sync(sync) => sync.renderer.needs_frame_warmup(),
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => handle.status().warmup_due(),
            PresentBackend::None => false,
        }
    }

    fn warmup_draws(&self) -> bool {
        match &self.backend {
            PresentBackend::Sync(sync) => sync.renderer.warmup_draws(),
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => handle.status().warmup_draws(),
            PresentBackend::None => false,
        }
    }

    fn frame_warmup_due_in(&self) -> Option<std::time::Duration> {
        match &self.backend {
            PresentBackend::Sync(sync) => sync.renderer.warmup_due_in(),
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => handle.status().warmup_due_in(),
            PresentBackend::None => None,
        }
    }

    fn awaits_pipelines(&self) -> bool {
        match &self.backend {
            PresentBackend::Sync(sync) => {
                sync.renderer.pipelines.awaits_pipelines()
                    || sync.renderer.layer_cache.paintings.at_work()
            }
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                let status = handle.status();
                let loaded = |flag: &std::sync::atomic::AtomicBool| {
                    flag.load(std::sync::atomic::Ordering::Relaxed)
                };
                loaded(&status.paints)
                    || loaded(&status.drew_placeholder)
                        && status.landing_is(crate::pipeline_compiler::Landing::unsettled)
            }
            PresentBackend::None => false,
        }
    }
}
