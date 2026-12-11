#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

pub use offscreen::{COMPOSITION_BYTES_PER_PIXEL, offscreen_render_target_for_tests};
pub use render::presentable_root_usages;
mod ablation;
mod apple_pool;
mod arc_trig_fill;
mod capture_hash;
mod captured_frame;
mod collect;
mod cpu_allocation_stats;
mod depth_gate;
mod device_error_sentry;
#[cfg(not(target_arch = "wasm32"))]
mod device_pipeline_cache;
mod draw_pass;
mod effect_renderer;
mod fast_cores;
mod fill_budget;
mod frame;
mod geometry;
mod idle_pool;
mod kept_pixels;
mod kept_pixels_file;
pub use kept_pixels_file::kept_pixels_build_key;
mod layer_cache;
mod renderer_impl;
pub use fast_cores::pin_current_thread_to_fast_cores;
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod first_screen_glsl;
mod fixed_pipeline;
mod frame_graph;
mod frame_packet;
mod frontend;
mod gpu_target;
mod host_gl;
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
pub use first_screen_glsl::{
    FirstScreenGlslError, first_screen_stages, list_first_screen_stages, use_first_screen_glsl,
};
#[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
mod gl_templates {
    include!(concat!(env!("OUT_DIR"), "/gl_templates.rs"));
}
#[cfg(test)]
#[path = "tests/gles_lowering.rs"]
mod gles_lowering;
mod glyph_run;
mod glyph_run_arena;
pub(crate) mod gpu_memory_budget;
pub(crate) mod gpu_stats;
mod initial_present;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod inline_present_runtime;
mod instant_triangles;
mod lazy_resource;
mod mesh_fallback;
mod offscreen;
mod opaque_prefix;
mod output_conversion;
mod pending_pipelines;
mod pipeline;
mod pipeline_compiler;
/// The file holding compiled pipelines and first-screen records between launches.
#[cfg(not(target_arch = "wasm32"))]
pub mod pipeline_disk_cache;
#[cfg(not(target_arch = "wasm32"))]
mod pipeline_persist;
mod pipeline_recorder;
mod pipeline_records;
/// Registration of build-time precompiled runtime shader variants.
pub mod precompiled_shaders;
#[cfg(not(target_arch = "wasm32"))]
mod present_handle;
#[cfg(not(target_arch = "wasm32"))]
mod present_observer;
#[cfg(not(target_arch = "wasm32"))]
mod present_runtime;
#[cfg(not(target_arch = "wasm32"))]
mod present_thread;
mod rc_slice_pool;
mod record_columns;
mod render;
mod retained_pass;
mod rrect_shadow;
mod run_geometry;
mod run_store;
mod scene;
mod scene_depth;
mod scene_pass;
mod scenes;
mod scissor;
mod shader_cache;
mod shaders;
mod shape_pipelines;
mod shared_shader;
mod target_state;
#[cfg(test)]
mod test_support;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod test_target;
mod text_system;
mod texture_2d;
mod thread_state;
mod window_packets;

use std::sync::Arc;

pub use captured_frame::CapturedFrame;
pub use cpu_allocation_stats::DebugCpuAllocationStats;
use cranpose_render_common::text_fonts::TextFonts;
pub use fill_budget::FreshFillLimit;
pub use frame_graph::pass_timing::{GpuPassTimingEntry, GpuPassTimingReport};
use frame_packet::RenderReturns;
pub use frame_packet::{CancelReason, PresentOutcome, PresentTimings};
use frontend::RendererFrontend;
pub(crate) use geometry::rect_to_quad;
pub use gpu_memory_budget::GpuMemoryBudget;
pub use gpu_stats::{
    BatchBreaks, FrameDamage, FrameStatsSnapshot as RenderStatsSnapshot, WindowRects,
};
pub use gpu_target::{AtlasViewportBounds, GpuTarget, optional_device_features};
pub use initial_present::{clear_to_background, clear_to_default_background};
use pipeline_compiler::PipelineCompilation;
#[cfg(not(target_arch = "wasm32"))]
use present_handle::PresentHandle;
#[cfg(not(target_arch = "wasm32"))]
use present_runtime::PresentRuntimeInit;
use render::{FrameOutput, FrameSubmit, GpuRenderer};
pub use render::{
    after_first_present, frame_clear_color, frames_presented,
    pipeline_builds::{ShaderCoverageStats, shader_coverage_stats},
    pipelines_created, pipelines_created_off_frame,
};
pub use scene::{HitRegion, Scene};
pub use scene_pass::SCENE_DEPTH_FORMAT;
pub use shared_shader::{shader_stages_flattened, shader_stages_folded};
pub use text_system::WgpuTextSystem;
pub use texture_2d::texture_2d_descriptor;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use {
    inline_present_runtime::InlinePresentRuntime,
    pipeline_compiler::{WorkerSpawnFailureGuard, background_compiles_in_flight},
    test_target::TestImages,
};
#[cfg(not(target_arch = "wasm32"))]
pub use {present_observer::PresentObserver, present_thread::PresentThread};

/// Why a [`WgpuRenderer`] call failed.
#[derive(Debug)]
pub enum WgpuRendererError {
    /// The renderer could not draw, with the reason: no GPU was initialized for synchronous
    /// rendering, there is no scene graph, or the GPU reported an error.
    Wgpu(String),
}

mod present_backend;
use present_backend::{PresentBackend, SyncPresenter};

/// What [`WgpuRenderer::publish_frame`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishOutcome {
    /// No scene graph exists; nothing to lower.
    NoGraph,
    /// The depth-one slot is occupied (or the renderer is not in threaded
    /// mode): NO packet was built — backpressure lands before lowering.
    NoCredit,
    /// A packet was built and handed to the present runtime.
    Published,
}

/// WGPU-based renderer for GPU-accelerated 2D rendering.
///
/// This renderer supports:
/// - GPU-accelerated shape rendering (rectangles, rounded rectangles)
/// - Gradients (solid, linear, radial)
/// - GPU text rendering via retained raster image batches
/// - Cross-platform support (Desktop, Web, Android)
pub struct WgpuRenderer {
    frontend: RendererFrontend,
    backend: PresentBackend,
    renderer_epoch: u64,
    surface_epoch: u64,
    on_device_lost: Option<DeviceLostHandler>,
    #[cfg(target_arch = "wasm32")]
    on_submit_settled: Option<std::rc::Rc<dyn Fn()>>,
    atlas_viewport: gpu_target::AtlasViewportConfig,
}

/// What a host runs when the device it handed a [`WgpuRenderer`] is lost,
/// after the loss is logged. It may run on any thread.
pub type DeviceLostHandler = Arc<dyn Fn() + Send + Sync>;

impl WgpuRenderer {
    /// Create a new WGPU renderer.
    ///
    /// * `fonts` – font bytes to load, ordered by priority (first = highest priority).
    ///   Pass `&[]` to load no fonts; text will not render until fonts are provided.
    ///
    /// Call [`init_gpu`][Self::init_gpu] before rendering.
    pub fn new(fonts: &[&'static [u8]]) -> Self {
        Self::with_text_system(WgpuTextSystem::from_fonts(fonts))
    }

    /// Create a renderer over fonts an app already built.
    pub fn with_text_fonts(fonts: TextFonts) -> Self {
        Self::with_text_system(WgpuTextSystem::from_text_fonts(fonts))
    }

    /// Create a renderer that hands the app the fonts of `text_system`.
    pub fn with_text_system(text_system: WgpuTextSystem) -> Self {
        Self {
            frontend: RendererFrontend::new(text_system.fonts().clone()),
            backend: PresentBackend::None,
            renderer_epoch: 0,
            surface_epoch: 0,
            on_device_lost: None,
            #[cfg(target_arch = "wasm32")]
            on_submit_settled: None,
            atlas_viewport: gpu_target::AtlasViewportConfig::default(),
        }
    }

    /// Runs `handler` when the device of a later `init_gpu` call is lost,
    /// so the host can open another device and hand it over.
    pub fn set_device_lost_handler(&mut self, handler: DeviceLostHandler) {
        self.on_device_lost = Some(handler);
    }

    /// Bounds layer-surface atlas viewports on later `init_gpu` calls to at
    /// most `max_viewport_dims`, intersected with the device's own limits.
    pub fn set_max_viewport_dims(&mut self, max_viewport_dims: Option<[u32; 2]>) {
        self.atlas_viewport.max_viewport_dims = max_viewport_dims;
    }

    /// Chooses whether layer-surface atlas passes on later `init_gpu` calls
    /// may set a viewport larger than the atlas attachment.
    pub fn set_atlas_viewport_bounds(&mut self, bounds: Option<AtlasViewportBounds>) {
        self.atlas_viewport.bounds = bounds;
    }

    fn sync_gpu_renderer(&self) -> Option<&GpuRenderer> {
        match &self.backend {
            PresentBackend::Sync(sync) => Some(&sync.renderer),
            _ => None,
        }
    }

    fn retire_live_backend(&mut self) {
        #[allow(unused_mut, reason = "only native targets change the backend")]
        let mut backend = std::mem::replace(&mut self.backend, PresentBackend::None);
        #[cfg(not(target_arch = "wasm32"))]
        if let PresentBackend::Threaded(handle) = &mut backend {
            while let Some(returns) = handle.try_drain() {
                self.frontend.apply_returns(returns);
            }
            handle.shutdown();
        }
        drop(backend);
    }

    /// Drops what the renderer holds on its device, for a host whose device
    /// is gone: the frees then reach the lost device, as a WebGL context
    /// that is lost ignores them, rather than the device that replaces it.
    /// [`Self::init_gpu`] gives the renderer a device again.
    pub fn release_gpu(&mut self) {
        self.retire_live_backend();
    }

    /// Initialize GPU resources with a WGPU device and queue.
    ///
    /// Replacing a live renderer (Android surface recreation, device loss)
    /// bumps the renderer epoch, so a packet built against the previous
    /// renderer is cancelled instead of drawn.
    pub fn init_gpu(&mut self, target: GpuTarget) {
        self.install_gpu(target, PipelineCompilation::Background);
    }

    /// [`init_gpu`][Self::init_gpu], compiling every pipeline where it is
    /// first needed instead of on the background compiler: no frame draws
    /// with a stand-in, which a reference frame in a test must not.
    #[doc(hidden)]
    pub fn init_gpu_compiling_inline_for_tests(&mut self, target: GpuTarget) {
        self.install_gpu(target, PipelineCompilation::Inline);
    }

    fn install_gpu(&mut self, target: GpuTarget, pipeline_compilation: PipelineCompilation) {
        let init = self.next_gpu_init(target, pipeline_compilation);
        let mut submit = FrameSubmit::new(&init);
        let mut renderer = GpuRenderer::new(init);
        renderer.set_memory_budget(self.frontend.memory_budget, &mut submit.executor);
        #[cfg(target_arch = "wasm32")]
        if let Some(waker) = &self.on_submit_settled {
            renderer
                .frame_txn
                .set_waker(Some(std::rc::Rc::clone(waker)));
        }
        self.backend = PresentBackend::Sync(Box::new(SyncPresenter { renderer, submit }));
    }

    // Retires the live backend, bumps the epoch, and prepares `target`'s init.
    fn next_gpu_init(
        &mut self,
        target: GpuTarget,
        pipeline_compilation: PipelineCompilation,
    ) -> gpu_target::GpuRendererInit {
        self.retire_live_backend();
        self.renderer_epoch = self.renderer_epoch.wrapping_add(1);
        self.frontend.reset_retained(pipeline_compilation);
        target.renderer_init(
            self.renderer_epoch,
            pipeline_compilation,
            self.on_device_lost.clone(),
            self.atlas_viewport,
        )
    }

    /// [`init_gpu`][Self::init_gpu] for the threaded present runtime
    /// (Android): the same epoch bump and planner replacement hygiene, but
    /// instead of constructing a `GpuRenderer` here, everything it needs —
    /// all owned, all `Send` — crosses to a spawned present thread that
    /// constructs its own (its `Rc` caches are thread-confined). Frames
    /// then flow through [`publish_frame`][Self::publish_frame] /
    /// [`drain_present_returns`][Self::drain_present_returns] under the
    /// depth-one credit protocol instead of [`render`][Self::render].
    ///
    /// * `waker` — wakes the producer's event loop after every returns
    ///   send (the Android frame waker).
    /// * `clock` — producer's monotonic nanosecond clock, so present-side
    ///   [`PresentTimings`] share the producer telemetry's clock domain;
    ///   `None` leaves timings at zero.
    /// * `observer` — runs on the present thread around every present to the
    ///   surface.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn init_gpu_threaded(
        &mut self,
        target: GpuTarget,
        waker: Arc<dyn Fn() + Send + Sync>,
        clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
        observer: Option<Box<dyn PresentObserver>>,
    ) -> Result<(), WgpuRendererError> {
        let mut gpu = self.next_gpu_init(target, PipelineCompilation::Background);
        gpu.startup_workers = gpu_target::StartupWorkers::Defer;
        let init = PresentRuntimeInit {
            gpu,
            memory_budget: self.frontend.memory_budget,
            clock,
            observer,
        };
        let handle = PresentHandle::spawn(init, waker).map_err(WgpuRendererError::Wgpu)?;
        self.backend = PresentBackend::Threaded(handle);
        Ok(())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
    #[doc(hidden)]
    pub fn init_gpu_inline_for_tests(&mut self, target: GpuTarget) -> InlinePresentRuntime {
        let mut gpu = self.next_gpu_init(target, PipelineCompilation::Background);
        gpu.startup_workers = gpu_target::StartupWorkers::Defer;
        let init = PresentRuntimeInit {
            gpu,
            memory_budget: self.frontend.memory_budget,
            clock: None,
            observer: None,
        };
        let (handle, state, msg_rx) = PresentHandle::new_inline(init, Arc::new(|| {}));
        self.backend = PresentBackend::Threaded(handle);
        InlinePresentRuntime::new(state, msg_rx)
    }

    /// Record that the surface was reconfigured (resize, format change,
    /// swapchain recreation): bumps the surface epoch stamped into every
    /// subsequent packet, so a packet built against the previous
    /// configuration is cancelled by the present stage instead of drawn.
    pub fn note_surface_reconfigured(&mut self) {
        self.surface_epoch = self.surface_epoch.wrapping_add(1);
    }

    /// Clears each frame to nothing instead of the framework's background,
    /// for a window whose surface composites with the desktop behind it. A
    /// renderer starts opaque; `false` puts the background back. Takes
    /// effect from the next frame, on either present backend.
    pub fn set_transparent_background(&mut self, transparent: bool) {
        self.frontend.transparent_background = transparent;
    }

    /// Bounds the fresh fills of the layer cache within any span of time,
    /// or lifts the bound with `None`. Takes effect from the next frame, on
    /// either present backend.
    pub fn set_fresh_fill_limit(&mut self, limit: Option<FreshFillLimit>) {
        self.frontend.fresh_fill_limit = limit;
    }

    /// The scale from logical to device pixels the renderer draws the root with, as last set
    /// by `Renderer::set_root_scale`. It starts at `1.0`.
    pub fn root_scale(&self) -> f32 {
        self.frontend.root_scale
    }

    /// Renders the scene into `texture` through `view`. A frame the renderer
    /// defers, such as one while the GPU still reads the upload buffers of
    /// many earlier frames, returns [`PresentOutcome::Cancelled`] and leaves
    /// `texture` as it was: the caller draws the scene again on a later tick.
    pub fn render(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let result =
            self.render_frame(texture, view, width, height, frame::ImageContent::Untracked);
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        result
    }

    /// Renders the frame into a surface's presentable image `frame`, through
    /// `view`. When the image carries the composition format and the capture
    /// usages, the scene renders into it directly and no output conversion
    /// pass runs. When the surface hands the image back with the frame it
    /// last presented (`wgpu::Surface::keep_presented_images`), the frame
    /// draws only what changed since that frame. When the surface hands its
    /// images out cleared, as a WebGPU canvas does, and the frames change a
    /// small part of a window drawn over more than twice, the renderer keeps
    /// the frame in a texture of its own, draws only what changed there and
    /// copies it into the image; see [`release_kept_copy`](Self::release_kept_copy).
    /// Callers must only present `frame` when [`PresentOutcome::Presented`] is returned.
    pub fn render_surface_texture(
        &mut self,
        frame: &wgpu::SurfaceTexture,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let image = frame::ImageContent::of(frame);
        self.render_frame(&frame.texture, view, width, height, image)
    }

    /// Clears `view` to the color a frame clears to before it draws. `view`
    /// is the image of a surface that just took a frame through
    /// [`render_surface_texture`](Self::render_surface_texture). The
    /// renderer drops its copy of that frame, so the next frame draws whole.
    /// A web page hides so a first frame that left out the draws of
    /// pipelines still compiling in the browser.
    #[cfg(target_arch = "wasm32")]
    pub fn hide_drawn_frame(&mut self, view: &wgpu::TextureView) {
        let Some(gpu_renderer) = self.sync_gpu_renderer() else {
            return;
        };
        clear_to_background(
            &gpu_renderer.device,
            &gpu_renderer.queue,
            view,
            frame_clear_color(self.frontend.transparent_background),
        );
        self.release_kept_copy();
    }

    /// Presents a surface image this renderer drew with
    /// [`render_surface_texture`](Self::render_surface_texture), on the queue
    /// that recorded it.
    ///
    /// Before [`init_gpu`](Self::init_gpu) there is no queue, and the image is
    /// released without being shown.
    pub fn present(&self, frame: wgpu::SurfaceTexture) {
        apple_pool::drain_after(|| match self.sync_gpu_renderer() {
            Some(gpu_renderer) => render::frame_history::present(&gpu_renderer.queue, frame),
            None => log::debug!("surface image released: the renderer has no GPU queue"),
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn service_pending_background_work(&self) {
        self.backend
            .service_pending_background_work(&self.frontend.pending_background_work);
    }

    /// Draws a swapchain image the way the present runtime does on a surface
    /// that keeps presented images: `index` is its place in a swapchain of
    /// `images` and `kept` says it holds the frame drawn into it last.
    #[doc(hidden)]
    pub fn render_swapchain_image_for_tests(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        index: u32,
        images: u32,
        kept: bool,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let result = self.render_frame(
            texture,
            view,
            texture.width(),
            texture.height(),
            frame::ImageContent::Numbered(frame::PresentedImage {
                index,
                kept,
                images,
            }),
        );
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        result
    }

    /// Draws an image the way a surface that hands out its images cleared,
    /// as a WebGPU canvas does, has it drawn.
    #[doc(hidden)]
    pub fn render_cleared_image_for_tests(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        let result = self.render_frame(
            texture,
            view,
            texture.width(),
            texture.height(),
            frame::ImageContent::Cleared,
        );
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        result
    }

    /// Lets go of the texture that keeps the last frame for a surface whose
    /// images come cleared (see
    /// [`render_surface_texture`](Self::render_surface_texture)), a window of
    /// memory. A runtime calls it once its app holds still; the next frame
    /// draws whole.
    pub fn release_kept_copy(&mut self) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.release_kept_copy();
            self.frontend.forget_held();
        }
    }

    fn render_frame(
        &mut self,
        texture: &wgpu::Texture,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        image: frame::ImageContent,
    ) -> Result<PresentOutcome, WgpuRendererError> {
        #[cfg(target_arch = "wasm32")]
        self.settle_ready_pending();
        self.frontend.landings = self.landings();
        let SyncPresenter {
            renderer: gpu_renderer,
            submit,
        } = self.backend.sync_mut()?;
        // A frame the GPU's lag defers builds nothing: its retry builds it
        // once, current.
        if gpu_renderer.uploads_behind(submit) {
            return Ok(PresentOutcome::Cancelled(CancelReason::UploadsBehind));
        }
        let epochs = (self.renderer_epoch, self.surface_epoch);
        let output = FrameOutput::display(texture, view, image);
        let draw = |packet, returns: &mut RenderReturns| {
            apple_pool::drain_after(|| {
                gpu_renderer.render(submit, (width, height), packet, epochs.1, returns, output)
            })
        };
        self.frontend
            .draw_window((width, height), epochs, image, draw)
            .ok_or_else(|| WgpuRendererError::Wgpu("scene graph is missing".to_string()))?
            .map_err(WgpuRendererError::Wgpu)
    }

    /// Whether the surface already shows the current scene at `width` by
    /// `height` device pixels: the frame drawn last into a surface that keeps
    /// its presented images, with nothing changed since. A platform asks
    /// before it takes the surface's next image, and when the surface shows
    /// the scene it takes no image, draws nothing and presents nothing.
    /// Otherwise the frame drawn next starts from the scene this collected.
    pub fn shows_scene(&mut self, width: u32, height: u32) -> bool {
        #[cfg(target_arch = "wasm32")]
        self.settle_ready_pending();
        self.frontend.landings = self.landings();
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return false;
        };
        #[cfg(target_arch = "wasm32")]
        if sync.renderer.frame_txn.retry_needed() || sync.renderer.frame_txn.is_deferred_for_slot()
        {
            return false;
        }
        let Some(packet) =
            self.frontend
                .take_packet(width, height, self.renderer_epoch, self.surface_epoch)
        else {
            return false;
        };
        let outcome = sync
            .renderer
            .shows(&mut sync.submit, &packet, (width, height));
        self.frontend.finish_shows(packet, outcome)
    }

    /// Render the current scene into an RGBA pixel buffer for robot tests.
    ///
    /// Uses the renderer's configured root scale.
    pub fn capture_frame(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<CapturedFrame, WgpuRendererError> {
        self.capture_frame_with_scale(width, height, self.frontend.root_scale)
    }

    /// Builds every pipeline the pipeline cache file records on the
    /// background compiler, and returns whether they were all built before
    /// `timeout`, or before `stop` said to stop. An app runs it after an
    /// update, before its next launch, so that launch finds them compiled;
    /// the renderer writes the file when it is dropped, and drops the builds
    /// not started. It draws nothing, and needs a renderer initialized for
    /// synchronous rendering.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn prepare_recorded_pipelines(
        &mut self,
        timeout: std::time::Duration,
        stop: &dyn Fn() -> bool,
    ) -> bool {
        let PresentBackend::Sync(sync) = &mut self.backend else {
            return false;
        };
        let gpu_renderer = &mut sync.renderer;
        let deadline = web_time::Instant::now() + timeout;
        let mut compiling = gpu_renderer.prepare_recorded();
        while compiling {
            let remaining = deadline.saturating_duration_since(web_time::Instant::now());
            if remaining.is_zero() || stop() {
                return false;
            }
            let step = remaining.min(std::time::Duration::from_millis(10));
            let _: bool = gpu_renderer.pipelines.compiler.wait_until_idle(step);
            compiling = gpu_renderer.pipelines.compiling();
        }
        true
    }

    /// Render the current scene into an RGBA pixel buffer with an explicit scale.
    ///
    /// `width` and `height` are in device pixels and `root_scale` is the scale from logical to
    /// device pixels. Needs a renderer initialized for synchronous rendering.
    pub fn capture_frame_with_scale(
        &mut self,
        width: u32,
        height: u32,
        root_scale: f32,
    ) -> Result<CapturedFrame, WgpuRendererError> {
        let SyncPresenter {
            renderer: gpu_renderer,
            submit,
        } = self.backend.sync_mut()?;
        let packet = self
            .frontend
            .build_frame_packet_with_scale(
                (width, height, root_scale),
                self.renderer_epoch,
                self.surface_epoch,
                frontend::PacketFor::Capture,
            )
            .ok_or_else(|| WgpuRendererError::Wgpu("scene graph is missing".to_string()))?;
        let mut returns = RenderReturns::default();
        let result = apple_pool::drain_after(|| {
            gpu_renderer.render_to_rgba_pixels(
                submit,
                (width, height),
                packet,
                self.surface_epoch,
                &mut returns,
            )
        });
        self.frontend.apply_returns(returns);
        let stats = gpu_renderer.last_frame_stats();
        #[cfg(not(target_arch = "wasm32"))]
        self.service_pending_background_work();
        let pixels = result.map_err(WgpuRendererError::Wgpu)?;
        Ok(CapturedFrame {
            width,
            height,
            pixels,
            stats,
        })
    }

    /// Threaded mode: whether the present thread takes a packet now. Two
    /// packets go in flight at most.
    /// The Android loop checks this BEFORE `shell.update()` so
    /// backpressure lands before the expensive update/lowering work.
    /// Always `true` on the sync path, which has no slot to fill.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_frame_credit(&self) -> bool {
        match &self.backend {
            PresentBackend::Threaded(handle) => handle.has_credit(),
            PresentBackend::Sync(_) | PresentBackend::None => true,
        }
    }

    /// Threaded mode: whether the present thread has handed back a frame
    /// that [`drain_present_returns`][Self::drain_present_returns] has not
    /// folded back yet, so draining it would free a publish credit. A loop
    /// out of credit can work on other things until this turns true.
    /// Always `false` outside threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn frame_credit_returned(&self) -> bool {
        match &self.backend {
            PresentBackend::Threaded(handle) => handle.has_undrained_return(),
            PresentBackend::Sync(_) | PresentBackend::None => false,
        }
    }

    /// Threaded mode: lower the current scene into a packet and hand it to
    /// the present runtime. Credit is checked FIRST — a `NoCredit` return
    /// means no packet was built at all (`frame_sequence` does not
    /// advance). Returns `NoCredit` (with an error log) when the renderer
    /// is not in threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn publish_frame(&mut self, width: u32, height: u32) -> PublishOutcome {
        self.frontend.landings = self.landings();
        let PresentBackend::Threaded(handle) = &mut self.backend else {
            log::error!("publish_frame called without a threaded present runtime");
            return PublishOutcome::NoCredit;
        };
        if !handle.has_credit() {
            return PublishOutcome::NoCredit;
        }
        let Some(packet) = self.frontend.build_frame_packet(
            width,
            height,
            self.renderer_epoch,
            self.surface_epoch,
        ) else {
            return PublishOutcome::NoGraph;
        };
        match handle.publish(packet) {
            Ok(()) => PublishOutcome::Published,
            Err(packet) => {
                let mut returns = RenderReturns::default();
                GpuRenderer::cancel_packet(*packet, CancelReason::SurfaceUnavailable, &mut returns);
                self.frontend.apply_returns(returns);
                log::error!("present runtime unavailable; frame recovered, not published");
                PublishOutcome::NoCredit
            }
        }
    }

    /// Threaded mode: fold every pending `RenderReturns` back into
    /// producer state and free the publish credit. Returns how many were
    /// drained. No-op outside threaded mode.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drain_present_returns(&mut self) -> usize {
        self.drain_present_returns_with(&mut |_, _, _| {})
    }

    /// [`drain_present_returns`][Self::drain_present_returns], reporting
    /// each drained frame's id, outcome and present-thread timings — the
    /// Android loop feeds its frame telemetry from this.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drain_present_returns_with(
        &mut self,
        on_return: &mut dyn FnMut(u64, PresentOutcome, PresentTimings),
    ) -> usize {
        let mut drained = 0;
        loop {
            let returns = {
                let PresentBackend::Threaded(handle) = &mut self.backend else {
                    break;
                };
                match handle.try_drain() {
                    Some(returns) => returns,
                    None => break,
                }
            };
            drained += 1;
            let frame_id = returns.frame_id;
            let outcome = returns.outcome;
            let timings = returns.timings;
            self.frontend.apply_returns(returns);
            on_return(frame_id, outcome, timings);
        }
        self.service_pending_background_work();
        drained
    }

    /// The thread this renderer hands its frames to, when it presents on one
    /// ([`init_gpu_threaded`][Self::init_gpu_threaded]); `None` when it
    /// draws on the calling thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn present_thread(&mut self) -> Option<PresentThread<'_>> {
        let PresentBackend::Threaded(handle) = &mut self.backend else {
            return None;
        };
        Some(PresentThread {
            handle,
            surface_epoch: &mut self.surface_epoch,
        })
    }

    /// Threaded mode: drain outstanding returns, stop the present thread
    /// and join it. The renderer returns to the uninitialized state.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn shutdown_present_runtime(&mut self) {
        if matches!(self.backend, PresentBackend::Threaded(_)) {
            self.retire_live_backend();
        }
    }

    /// The OS id of the thread that presents frames, once that thread has
    /// started, on systems whose scheduler hints name threads by one.
    /// `None` when frames present on the calling thread.
    pub fn present_thread_id(&self) -> Option<i32> {
        match &self.backend {
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                let id = handle
                    .status()
                    .thread_id
                    .load(std::sync::atomic::Ordering::Relaxed);
                (id != 0).then_some(id)
            }
            _ => None,
        }
    }

    /// The producer's monotone packet sequence: the `frame_id` stamped on
    /// the most recently lowered packet. After a `Published` outcome this
    /// is the published frame's id (the Android loop keys its telemetry on
    /// it); it also proves a `NoCredit` publish never lowered a frame.
    pub fn last_published_frame_id(&self) -> u64 {
        self.frontend.frame_sequence
    }

    /// The counters of the most recent frame the renderer drew, or `None` before it drew one.
    pub fn last_frame_stats(&self) -> Option<RenderStatsSnapshot> {
        match &self.backend {
            PresentBackend::Sync(sync) => sync.renderer.last_frame_stats(),
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => *handle
                .status()
                .last_frame_stats
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            PresentBackend::None => None,
        }
    }

    /// Whether the pipeline cache file held an earlier launch's first screen,
    /// whose pipelines build ahead of this renderer's first frame; `false`
    /// for a first launch or emptied caches, whose first frame builds its
    /// pipelines, and for a renderer that does not draw on the calling
    /// thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn first_screen_recorded(&self) -> bool {
        self.sync_gpu_renderer()
            .is_some_and(GpuRenderer::first_screen_recorded)
    }

    /// The pipelines this renderer's first screen drew with, encoded for
    /// [`Self::build_first_screen_pipelines`] in a later launch. `None`
    /// until the first screen ends, two seconds after the first frame and
    /// later by every wait for a pipeline, and for a renderer that does not
    /// draw on the calling thread.
    pub fn first_screen_pipelines(&self) -> Option<Vec<u8>> {
        self.sync_gpu_renderer()
            .and_then(|renderer| renderer.pipelines.first_screen_pipelines())
    }

    /// Builds now the pipelines one set in `records` names: sets
    /// [`Self::first_screen_pipelines`] wrote, one after another, each at the
    /// size its first frame drew. A web page calls this as its renderer
    /// starts, so the browser compiles them while the page composes its
    /// first screen. Of the sets drawn on this renderer's backend by a build
    /// with the same layout of pipeline keys, the one drawn nearest to
    /// `viewport` pixels builds: a phone's screen and a desktop window's
    /// draw with different pipelines, and a frame that waits for pipelines
    /// it does not draw with comes later. A renderer that does not draw on
    /// the calling thread builds nothing.
    pub fn build_first_screen_pipelines(&mut self, records: &[u8], viewport: (u32, u32)) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.build_first_screen(records, viewport);
        }
    }

    /// GPU milliseconds by pass label, aggregated since the last `[GPU-PASS]`
    /// print. Empty unless `CRANPOSE_GPU_PASS_TIMING` armed pass timing on a
    /// device with [`wgpu::Features::TIMESTAMP_QUERY`].
    pub fn gpu_pass_timings(&self) -> GpuPassTimingReport {
        match &self.backend {
            PresentBackend::Sync(sync) => sync.submit.executor.pass_timing_report(),
            _ => GpuPassTimingReport::default(),
        }
    }

    /// The sizes and capacities of the renderer's CPU-side scene data, scratch buffers and
    /// caches, for memory diagnostics. The members of a renderer that does not draw on the
    /// calling thread cover the scene only.
    pub fn debug_cpu_allocation_stats(&self) -> DebugCpuAllocationStats {
        let mut stats = self.backend.debug_cpu_allocation_stats();
        #[cfg(not(target_arch = "wasm32"))]
        if let PresentBackend::Threaded(handle) = &self.backend {
            stats.render_damage_allocations = handle.render_damage_allocations();
        }
        self.frontend.fill_cpu_allocation_stats(&mut stats);
        stats
    }

    /// Starts a frame drawn while none has shown whole yet. Such a frame
    /// builds the pipelines it expects a later frame to need at its end, so
    /// the browser compiles them behind the frame's own.
    #[cfg(target_arch = "wasm32")]
    pub fn begin_first_frame(&self) {
        if let Some(gpu_renderer) = self.sync_gpu_renderer() {
            gpu_renderer.pipelines.compiler.begin_first_frame();
        }
    }

    /// Tells the renderer that the pipelines the browser compiled in the
    /// background landed (`wgpu::Device::compile_pipelines_in_background`).
    /// Earlier frames left out the draws that use them: the next frame drops
    /// what those frames drew and kept, and draws again what they left out.
    #[cfg(target_arch = "wasm32")]
    pub fn background_pipelines_landed(&mut self) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.background_pipelines_landed();
        }
    }

    /// Tells the renderer that the browser compiles the pipelines it creates
    /// from now on in the background (`wgpu::Device::compile_pipelines_in_background`).
    /// On WebGPU the first screen draws its shapes with a general pipeline,
    /// whose one compile stands in for the specialized ones; those it builds
    /// once this is called, and draws switch to each as it lands. A
    /// renderer whose target is no browser's builds nothing more for it.
    pub fn compile_pipelines_in_background(&mut self) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            sync.renderer.pipelines.compile_pipelines_in_background();
        }
    }

    /// Return the WGPU device when GPU resources are initialized.
    /// Sync backend only (desktop/web reconfigure paths); the threaded
    /// runtime owns its device on the present thread.
    pub fn try_device(&self) -> Option<&wgpu::Device> {
        self.sync_gpu_renderer().map(|r| &*r.device)
    }

    #[doc(hidden)]
    pub fn try_queue_for_tests(&self) -> Option<&wgpu::Queue> {
        self.sync_gpu_renderer().map(|r| &*r.queue)
    }

    #[doc(hidden)]
    pub fn device_error_count_for_tests(&self) -> u64 {
        self.sync_gpu_renderer()
            .map_or(0, GpuRenderer::device_error_count)
    }

    #[doc(hidden)]
    pub fn build_frame_packet_for_tests(
        &mut self,
        width: u32,
        height: u32,
    ) -> Option<HeldFramePacket> {
        self.frontend.landings = self.landings();
        self.frontend
            .build_frame_packet(width, height, self.renderer_epoch, self.surface_epoch)
            .map(HeldFramePacket)
    }

    // The renderer's count of pipeline landings, which a window packet built
    // now culls by.
    fn landings(&mut self) -> Option<u64> {
        match &mut self.backend {
            PresentBackend::Sync(sync) => Some(sync.renderer.pipelines.count_landings()),
            #[cfg(not(target_arch = "wasm32"))]
            PresentBackend::Threaded(handle) => {
                handle.status().landing.get().map(|landing| landing.built())
            }
            PresentBackend::None => None,
        }
    }
}

#[doc(hidden)]
pub struct HeldFramePacket(frame_packet::FramePacket);

impl Default for WgpuRenderer {
    fn default() -> Self {
        Self::new(&[])
    }
}

#[cfg(test)]
#[path = "tests/wgpu_tests.rs"]
mod tests;
