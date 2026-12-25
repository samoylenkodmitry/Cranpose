#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

pub use offscreen::{COMPOSITION_BYTES_PER_PIXEL, offscreen_render_target_for_tests};
pub use render::presentable_root_usages;
mod ablation;
mod anv_fast_clear;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(cranos_target)
))]
mod anv_hal;
mod apple_pool;
mod arc_trig_fill;
#[cfg(not(target_arch = "wasm32"))]
mod cache_folder;
mod capture_hash;
mod captured_frame;
mod collect;
mod cpu_allocation_stats;
mod depth_gate;
mod device_error_sentry;
#[cfg(not(target_arch = "wasm32"))]
mod device_pipeline_cache;
mod draw_cost;
mod draw_pass;
mod effect_renderer;
mod fast_cores;
mod fill_budget;
mod frame;
mod geometry;
mod idle_pool;
mod kept_pixels;
mod kept_pixels_file;
#[cfg(not(target_arch = "wasm32"))]
mod kept_pixels_restore;
#[cfg(not(target_arch = "wasm32"))]
mod shared_device_pipelines;
pub use kept_pixels_file::kept_pixels_build_key;
mod kept_texture;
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
#[cfg(not(target_arch = "wasm32"))]
mod folded_stage_cache;
#[cfg(test)]
#[path = "tests/gles_lowering.rs"]
mod gles_lowering;
mod glyph_run_arena;
pub(crate) mod gpu_memory_budget;
pub(crate) mod gpu_stats;
mod initial_present;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
mod inline_present_runtime;
mod instant_triangles;
mod lazy_resource;
mod mesh_fallback;
#[cfg(not(target_arch = "wasm32"))]
mod next_backend;
mod offscreen;
mod opaque_prefix;
mod output_conversion;
mod paintings;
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
/// Registration and lookup of build-time precompiled general shader stages.
pub mod precompiled_stages;
#[cfg(not(target_arch = "wasm32"))]
mod present_handle;
#[cfg(not(target_arch = "wasm32"))]
mod present_observer;
#[cfg(not(target_arch = "wasm32"))]
mod present_queue;
#[cfg(not(target_arch = "wasm32"))]
mod present_runtime;
#[cfg(not(target_arch = "wasm32"))]
mod present_thread;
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
#[cfg(vulkan_spirv_cache)]
mod spirv_codegen;
#[cfg(vulkan_spirv_cache)]
mod spirv_disk_cache;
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
pub use shaders::PictureShader;
pub use shared_shader::{shader_stages_flattened, shader_stages_folded};
#[cfg(vulkan_spirv_cache)]
pub use spirv_disk_cache::spirv_cache_hits;
/// Returns how many folded Vulkan shader stages this process loaded from the
/// persisted SPIR-V stage cache without invoking runtime WGSL parsing or folding.
#[cfg(not(vulkan_spirv_cache))]
pub fn spirv_cache_hits() -> u64 {
    0
}
pub use text_system::WgpuTextSystem;
pub use texture_2d::texture_2d_descriptor;
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub use {
    inline_present_runtime::InlinePresentRuntime,
    kept_pixels_restore::KeptRestoreExitGuard,
    pipeline_compiler::{
        CompileHoldGuard, CompileHoldPoint, WorkerSpawnFailureGuard, background_compile_threads,
        background_compiles_in_flight,
    },
    present_thread::{FrameHold, HoldPoint},
    shared_shader::parsed_shaders_held,
    test_target::TestImages,
};
#[cfg(not(target_arch = "wasm32"))]
pub use {
    next_backend::{InlineAdoption, NextBackend},
    present_observer::PresentObserver,
    present_thread::{PresentThread, SurfaceHeld},
};

/// Why a [`WgpuRenderer`] call failed.
#[derive(Debug)]
pub enum WgpuRendererError {
    /// The renderer could not draw, with the reason: no GPU was initialized for synchronous
    /// rendering, there is no scene graph, or the GPU reported an error.
    Wgpu(String),
}

mod present_backend;
use present_backend::{PresentBackend, SyncPresenter, SyncPresenterBox};
mod frame_publish;
pub use frame_publish::PublishOutcome;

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
    font_hinting: cranpose_text::FontHinting,
    // The texture that `render_kept_texture` drew into last.
    kept_texture: Option<wgpu::Texture>,
    // The backend made ready to take the frames over, and the present
    // threads that stop on their own time after they drew the frames.
    #[cfg(not(target_arch = "wasm32"))]
    next: next_backend::Next,
    #[cfg(not(target_arch = "wasm32"))]
    retired: Vec<std::thread::JoinHandle<()>>,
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
        precompiled_shaders::register_bundled_metal_archives();
        Self {
            frontend: RendererFrontend::new(text_system.fonts().clone()),
            backend: PresentBackend::None,
            renderer_epoch: 0,
            surface_epoch: 0,
            on_device_lost: None,
            #[cfg(target_arch = "wasm32")]
            on_submit_settled: None,
            atlas_viewport: gpu_target::AtlasViewportConfig::default(),
            font_hinting: cranpose_text::FontHinting::None,
            kept_texture: None,
            #[cfg(not(target_arch = "wasm32"))]
            next: next_backend::Next::None,
            #[cfg(not(target_arch = "wasm32"))]
            retired: Vec::new(),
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

    /// Chooses how later `init_gpu` calls hint the glyphs of text of
    /// `TextMotion::Static`. A renderer starts with `FontHinting::None`.
    pub fn set_font_hinting(&mut self, hinting: cranpose_text::FontHinting) {
        self.font_hinting = hinting;
    }

    fn sync_gpu_renderer(&self) -> Option<&GpuRenderer> {
        match &self.backend {
            PresentBackend::Sync(sync) => Some(&sync.renderer),
            _ => None,
        }
    }

    // Lets the live backend go without waiting for a frame its thread draws.
    fn retire_live_backend(&mut self) {
        let backend = std::mem::replace(&mut self.backend, PresentBackend::None);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cancel_next_backend();
            let mut backend = backend;
            if let PresentBackend::Threaded(handle) = &mut backend {
                while let Some(returns) = handle.try_drain() {
                    self.frontend.apply_returns(returns);
                }
            }
            self.retire(backend);
        }
        #[cfg(target_arch = "wasm32")]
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
        // Without templates a page writes the GLSL of every built-in shader itself.
        #[cfg(all(target_arch = "wasm32", not(feature = "gl-templates")))]
        wgpu::enable_wgsl_on_gl();
        let init = self.next_gpu_init(target, pipeline_compilation);
        self.backend = PresentBackend::Sync(self.sync_presenter(init));
    }

    // A renderer that draws on the calling thread, built from `init`.
    fn sync_presenter(&self, init: gpu_target::GpuRendererInit) -> SyncPresenterBox {
        let mut submit = FrameSubmit::new(&init);
        let mut renderer = GpuRenderer::new(init);
        renderer.set_memory_budget(self.frontend.memory_budget, &mut submit.executor);
        #[cfg(target_arch = "wasm32")]
        if let Some(waker) = &self.on_submit_settled {
            renderer
                .frame_txn
                .set_waker(Some(std::rc::Rc::clone(waker)));
        }
        SyncPresenterBox::new(SyncPresenter { renderer, submit })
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
        self.gpu_init(target, self.renderer_epoch, pipeline_compilation)
    }

    fn gpu_init(
        &self,
        target: GpuTarget,
        renderer_epoch: u64,
        pipeline_compilation: PipelineCompilation,
    ) -> gpu_target::GpuRendererInit {
        let init = target.renderer_init(
            renderer_epoch,
            pipeline_compilation,
            self.on_device_lost.clone(),
            self.atlas_viewport,
        );
        gpu_target::GpuRendererInit {
            font_hinting: self.font_hinting,
            ..init
        }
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
        self.retire_live_backend();
        self.renderer_epoch = self.renderer_epoch.wrapping_add(1);
        self.frontend
            .reset_retained(PipelineCompilation::Background);
        let handle = self.spawn_present_thread(
            target,
            self.renderer_epoch,
            None,
            gpu_target::StartupWorkers::AfterPlaceholder,
            waker,
            (clock, observer),
        )?;
        self.backend = PresentBackend::Threaded(handle);
        Ok(())
    }

    // A present thread with a renderer of `renderer_epoch` on `target`.
    #[cfg(not(target_arch = "wasm32"))]
    fn spawn_present_thread(
        &self,
        target: GpuTarget,
        renderer_epoch: u64,
        shared_images: Option<render::SharedImageTextures>,
        startup_workers: gpu_target::StartupWorkers,
        waker: Arc<dyn Fn() + Send + Sync>,
        (clock, observer): (
            Option<present_runtime::PresentClock>,
            Option<present_runtime::BoxedPresentObserver>,
        ),
    ) -> Result<PresentHandle, WgpuRendererError> {
        let mut gpu = self.gpu_init(target, renderer_epoch, PipelineCompilation::Background);
        gpu.startup_workers = startup_workers;
        gpu.shared_images = shared_images;
        let init = PresentRuntimeInit {
            gpu,
            memory_budget: self.frontend.memory_budget,
            clock,
            observer,
        };
        PresentHandle::spawn(init, waker).map_err(WgpuRendererError::Wgpu)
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
        self.end_frame(&result);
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
    pub fn present(&mut self, frame: wgpu::SurfaceTexture) {
        apple_pool::drain_after(|| match self.sync_gpu_renderer() {
            Some(gpu_renderer) => render::frame_history::present(&gpu_renderer.queue, frame),
            None => log::debug!("surface image released: the renderer has no GPU queue"),
        });
        self.end_frame(&Ok(PresentOutcome::Presented));
    }

    // Does the work that waits for the end of a frame, which came to `result`.
    fn end_frame(&mut self, result: &Result<PresentOutcome, WgpuRendererError>) {
        if let PresentBackend::Sync(sync) = &mut self.backend {
            let motion = result.as_ref().ok().copied();
            sync.renderer
                .advance_painting(motion.and_then(paintings::PageMotion::of));
        }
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
        self.end_frame(&result);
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
        self.end_frame(&result);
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
        // once, current. A lost device cancels immediately so host recovery
        // runs instead of deferring forever on `UploadsBehind`.
        if let Err(reason) = apple_pool::drain_after(|| gpu_renderer.check_uploads_behind(submit)) {
            return Ok(PresentOutcome::Cancelled(reason));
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
        let sync = &mut **sync;
        let outcome = sync
            .renderer
            .shows(&mut sync.submit, &packet, (width, height));
        let shown = self.frontend.finish_shows(packet, outcome);
        if shown {
            self.end_frame(&Ok(PresentOutcome::Unchanged));
        }
        shown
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
    /// logical size its first frame drew. A web page calls this as its renderer
    /// starts, so the browser compiles them while the page composes its
    /// first screen. Of the sets drawn on this renderer's backend by a build
    /// with the same layout of pipeline keys, the one drawn nearest to
    /// `viewport` logical pixels builds, the last of two as near: a phone's
    /// screen and a desktop window's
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
            PresentBackend::Threaded(handle) => handle
                .status()
                .landing
                .get()
                .map(|landing| landing.visible_built()),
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

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WgpuRenderer {
    // A present thread that drew the frames before writes what its renderer
    // compiled as it stops: the renderer waits for it.
    fn drop(&mut self) {
        next_backend::join_retired(self.retired.drain(..));
    }
}

#[cfg(test)]
#[path = "tests/wgpu_tests.rs"]
mod tests;
