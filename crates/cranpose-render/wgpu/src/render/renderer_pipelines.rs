//! The renderer's pipelines: the shape, image, glyph, shadow and mesh
//! pipelines with their shaders, layouts and samplers, the pipeline cache,
//! and the compiler and recorder that build and remember them.

use std::{cell::Cell, sync::Arc};

use cranpose_ui_graphics::{BlendMode, ImagePixelFormat};

use super::{
    CompileLane, CompilerSend, FixedPipeline, GlyphDrawCmd, GlyphInstances, GlyphQuads,
    ImageBindGroups, ImageDrawCmd, ImageVariant, PassDepth, PassFrame, Pending, ShapePipelines,
    SharedShader, TurnedGlyph, ViewportUniforms, create_glyph_atlas_pipeline,
    create_image_pipeline,
};
pub(crate) use crate::pending_pipelines::StandIns;
use crate::{
    draw_pass::TrackedPass,
    fill_budget::Deferral,
    gpu_stats::FrameStats,
    instant_triangles::{InstantBuffers, InstantDraw, InstantStandIn, InstantTriangles},
    pending_pipelines::{DeferredFills, FrameLanding, PendingKind, PendingPipeline},
    pipeline_compiler::PipelineCompiler,
    rrect_shadow::create_rrect_shadow_pipeline,
    run_store::RunDrawCall,
    shaders,
    shape_pipelines::PipelineDemand,
};

pub(super) const IMAGE_SRC_OVER_PIPELINES: [&str; 8] = [
    "image/src-over",
    "image/src-over/depth",
    "image/src-over/alpha-mask",
    "image/src-over/alpha-mask/depth",
    "image/src-over/rounded",
    "image/src-over/rounded/depth",
    "image/src-over/alpha-mask/rounded",
    "image/src-over/alpha-mask/rounded/depth",
];

pub(super) const IMAGE_DST_OUT_PIPELINES: [&str; 8] = [
    "image/dst-out",
    "image/dst-out/depth",
    "image/dst-out/alpha-mask",
    "image/dst-out/alpha-mask/depth",
    "image/dst-out/rounded",
    "image/dst-out/rounded/depth",
    "image/dst-out/alpha-mask/rounded",
    "image/dst-out/alpha-mask/rounded/depth",
];

pub(super) const GLYPH_ATLAS_PIPELINES: [&str; 6] = [
    "glyph/atlas",
    "glyph/atlas/depth",
    "glyph/atlas/aligned",
    "glyph/atlas/aligned/depth",
    "glyph/atlas/turned",
    "glyph/atlas/turned/depth",
];

pub(super) const RRECT_SHADOW_PIPELINES: [&str; 2] = ["shadow/rrect", "shadow/rrect/depth"];

#[cfg(not(target_arch = "wasm32"))]
pub(super) const MESH_FALLBACK_PIPELINES: [&str; 2] = ["mesh/fallback", "mesh/fallback/depth"];

// The shaders of images, glyphs and round rect shadows, whose pipelines
// bind the viewport uniform and, but for shadows, a texture: `layouts`.
pub(super) fn overlay_shaders(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    (uniform, texture): (&wgpu::BindGroupLayout, &wgpu::BindGroupLayout),
) -> [SharedShader; 3] {
    let textured = [Some(uniform), Some(texture)];
    [
        SharedShader::new(device, backend, "Image Shader", shaders::IMAGE, &textured),
        SharedShader::new(
            device,
            backend,
            "Glyph Atlas Shader",
            shaders::GLYPH_ATLAS,
            &textured,
        ),
        SharedShader::new(
            device,
            backend,
            "Round Rect Shadow Shader",
            shaders::RRECT_SHADOW,
            &[Some(uniform)],
        ),
    ]
}

// What a fixed draw takes: its own pipeline, the instant one while its own
// compiles, or nothing, when it is left out until its own lands.
pub(crate) enum FixedDraw<'a> {
    Own(&'a wgpu::RenderPipeline),
    Instant(InstantStandIn<'a>),
    LeftOut,
}

pub(crate) struct RendererPipelines {
    // The device, target format and backend every pipeline here builds
    // for; a job that builds one off the frame holds the device.
    pub(super) device: Arc<wgpu::Device>,
    pub(crate) composition_format: wgpu::TextureFormat,
    pub(crate) adapter_backend: wgpu::Backend,
    pub(crate) pipeline_cache: Option<wgpu::PipelineCache>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) _pipeline_cache_watcher: Option<crate::pipeline_disk_cache::PersistWatcher>,
    /// The pipelines recent launches of another build drew with, built once
    /// this renderer's first frame is drawn.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) recent_after_update: Option<Arc<crate::pipeline_records::PipelineRecords>>,
    /// What this renderer draws with, for the next launches.
    pub(crate) recorder: crate::pipeline_recorder::PipelineRecorder,
    /// The background compiler, which builds a pass's missing pipelines side
    /// by side.
    pub(crate) compiler: PipelineCompiler,
    /// Where the background compiler says a pipeline a placeholder waited
    /// for landed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) landing: Option<Arc<crate::pipeline_compiler::Landing>>,
    // The landings counted when this frame started: on native, the
    // pipelines the background threads had built.
    pub(crate) built_at_frame_start: u64,
    /// Whether this frame drew a placeholder in place of an effect whose
    /// pipelines were compiling, or left out a draw whose pipeline was.
    pub(crate) drew_placeholder: Cell<bool>,
    pub(crate) stand_ins: StandIns,
    pub(crate) shape_pipelines: ShapePipelines,
    /// Image and glyph pipelines for passes without and with a depth buffer.
    pub(crate) image_pipeline: [FixedPipeline; 8],
    pub(crate) image_pipeline_dst_out: [FixedPipeline; 8],
    /// Indexed by depth, then turned: see [`Self::glyph_atlas_pipeline`].
    pub(crate) glyph_atlas_pipeline: [FixedPipeline; 6],
    /// Round rect shadow pipelines without and with a depth buffer.
    pub(crate) rrect_shadow_pipeline: [FixedPipeline; 2],
    /// The pipelines shape draws take while their own compile, without and
    /// with a depth buffer (see [`crate::mesh_fallback`]). The web's frames
    /// build their shape pipelines, or stand one in.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) mesh_pipelines: [FixedPipeline; 2],
    // What fixed draws take while their own pipelines compile (see
    // `crate::instant_triangles`); the web builds them where it draws.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) instant: crate::instant_triangles::InstantPipelines,
    pub(crate) image_shader: SharedShader,
    pub(crate) glyph_atlas_shader: SharedShader,
    pub(crate) rrect_shadow_shader: SharedShader,
    pub(crate) uniform_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) image_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) image_nearest_sampler: wgpu::Sampler,
    pub(crate) image_linear_sampler: wgpu::Sampler,
}

impl RendererPipelines {
    /// Whether a draw in `range` of `draws` still waits for its shape
    /// pipeline, so it takes fallback triangles.
    pub(crate) fn awaits_shape_pipeline(
        &self,
        draws: &[RunDrawCall],
        range: std::ops::Range<usize>,
    ) -> bool {
        draws.get(range).is_some_and(|draws| {
            draws
                .iter()
                .any(|draw| self.shape_pipelines.get(draw.key).is_none())
        })
    }

    /// See [`crate::WgpuRenderer::compile_pipelines_in_background`].
    pub(crate) fn compile_pipelines_in_background(&mut self) {
        self.shape_pipelines.build_in_background();
        #[cfg(target_arch = "wasm32")]
        self.compiler.compile_in_background();
    }

    pub(crate) fn end_frame(&mut self, scene_motion: crate::frame_packet::SceneMotion) {
        self.shape_pipelines.build_wanted();
        self.compiler.end_frame(scene_motion, &self.device);
    }

    // How many times pipelines landed that a draw may stand in for: a
    // stand-in drawn at the same count draws the same pixels. The
    // compiler's threads count their builds; on the web the compiler
    // counts WebGL's paced builds and the pipelines a WebGPU page compiled
    // in the background. The specialized shape pipelines that the universal
    // one drew for count as `count_landings` finds them landed.
    pub(crate) fn landings(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        let built = self.landing.as_ref().map_or(0, |landing| landing.built());
        #[cfg(target_arch = "wasm32")]
        let built = self.compiler.landings();
        built + self.shape_pipelines.landings() + self.stand_ins.deferrals.get()
    }

    // `landings` as the frame's start counted them. A frame holds its pixels at this count: a
    // build that lands later in the frame counts in the next frame, which also takes its landing
    // and drops what may hold the stand-in that the build replaces. Counted later, the frame
    // would hold a stand-in at a count that no landing moves again.
    pub(crate) fn landings_at_frame_start(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.built_at_frame_start
                + self.shape_pipelines.landings()
                + self.stand_ins.deferrals.get()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.built_at_frame_start
        }
    }

    // Starts a frame's count of landings: whether a pipeline that a stand-in
    // waited for landed, so the kept layers and blurred shadows, which may
    // hold that stand-in, go. On native the compiler's threads tell it. On
    // the web a landing counted since the last frame does while the kept
    // drawing may hold stand-ins: WebGL's paced builds, the pipelines the
    // browser compiled in the background, the shapes among them.
    pub(crate) fn take_landing_at_frame_start(
        &mut self,
        culled_landings: Option<u64>,
    ) -> FrameLanding {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let deferred = self.stand_ins.take_deferred();
            let deferred_due = deferred == DeferredFills::Due;
            let Some(landing) = &self.landing else {
                return FrameLanding {
                    any_landed: deferred_due,
                    deferred,
                };
            };
            let current = landing.built();
            if let Some(cap) = culled_landings
                && cap < current
            {
                let next = cap.max(self.built_at_frame_start);
                let built_landed = std::mem::replace(&mut self.built_at_frame_start, next) != next
                    && self.stand_ins.kept();
                return FrameLanding {
                    any_landed: deferred_due | built_landed,
                    deferred,
                };
            }
            // Read `take_landed` before `built`: `after_build` increments `built`
            // before setting `landed`, so observing `landed == true` guarantees
            // `built` already includes that build.
            let landed = landing.take_landed();
            let built = landing.built();
            let next = match culled_landings {
                Some(cap) => built.min(cap).max(self.built_at_frame_start),
                None => built,
            };
            if next < built {
                landing.await_since(next);
            }
            let built_landed = std::mem::replace(&mut self.built_at_frame_start, next) != next
                && self.stand_ins.kept();
            FrameLanding {
                any_landed: (next == built && landed) | deferred_due | built_landed,
                deferred,
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = culled_landings;
            let deferred = self.stand_ins.take_deferred();
            let landings = self.landings();
            let started = std::mem::replace(&mut self.built_at_frame_start, landings);
            FrameLanding {
                any_landed: (started != landings && self.stand_ins.kept())
                    || deferred == DeferredFills::Due,
                deferred,
            }
        }
    }

    // The count of landings for the frame about to be built, with the
    // specialized shape pipelines that landed since the last look counted.
    pub(crate) fn count_landings(&mut self) -> u64 {
        self.shape_pipelines.count_landings();
        self.landings()
    }

    /// Whether the background compiler has a queued pipeline left to build.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn compiling(&self) -> bool {
        self.landing
            .as_ref()
            .is_some_and(|landing| landing.in_flight())
    }

    /// Readies the pipeline of each key `pipelines` holds and, in a pass
    /// with a depth buffer, the one laying down its opaque interiors (see
    /// [`ShapePipelines::ensure`]), leaving `pipelines` empty.
    pub(crate) fn ensure_run_pipelines(&mut self, pipelines: &mut PipelineDemand) {
        for key in pipelines.drain() {
            self.shape_pipelines.ensure(key);
            if let Some(interior) = key.interior() {
                self.shape_pipelines.ensure(interior);
            }
        }
    }

    /// The lane a pass queues its image, glyph, shadow and composite
    /// pipelines on. Where the compiler's threads run, those draws are left
    /// out until their pipelines land, so they go on the demand lane, ahead
    /// of the shape pipelines, whose draws take fallback triangles.
    pub(crate) fn frame_lane(&self) -> CompileLane {
        if self.compiler.is_active() {
            CompileLane::Demanded
        } else {
            CompileLane::WarmUp
        }
    }

    pub(crate) fn image_pipeline_resource(
        &self,
        blend_mode: BlendMode,
        variant: ImageVariant,
    ) -> &FixedPipeline {
        let pipelines = match blend_mode {
            BlendMode::DstOut => &self.image_pipeline_dst_out,
            _ => &self.image_pipeline,
        };
        &pipelines[variant.depth.index()
            + 2 * usize::from(variant.alpha_mask)
            + 4 * usize::from(variant.rounded)]
    }

    /// The compiler's account of the pipelines it builds, for a runtime that
    /// reads it off the present thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn landing(&self) -> Option<Arc<crate::pipeline_compiler::Landing>> {
        self.landing.clone()
    }

    /// Calls `wake` from the compiling thread when a pipeline a placeholder
    /// waited for lands, so an app with nothing else to draw draws again.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wake_on_landing(&self, wake: Box<dyn Fn() + Send + Sync>) {
        if let Some(landing) = &self.landing {
            landing.wake_with(wake);
        }
    }

    /// Queues on the demanded lane the shape pipelines `keys` name, their interiors and the
    /// stand-ins of a pass with a depth buffer (instant, aligned glyphs), handing `awaited` each.
    pub(crate) fn demand_depth(
        &mut self,
        keys: &PipelineDemand,
        awaited: &mut Vec<Pending<wgpu::RenderPipeline>>,
    ) {
        for key in keys.keys() {
            self.shape_pipelines
                .demand_with_interior(key, &mut |pending| awaited.push(pending));
        }
        let (depth, lane) = (PassDepth::On, CompileLane::Demanded);
        let aligned = self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Aligned);
        awaited.extend(
            aligned.prefetch(lane, &self.compiler, self.adapter_backend, || {
                self.glyph_atlas_pipeline_job(depth, GlyphQuads::Aligned)
            }),
        );
        #[cfg(not(target_arch = "wasm32"))]
        awaited.extend(self.instant.pipeline(PassDepth::On).prefetch(
            CompileLane::Demanded,
            &self.compiler,
            self.adapter_backend,
            || {
                let cache = self.pipeline_cache.clone();
                self.instant
                    .job(&self.device, cache, self.composition_format, PassDepth::On)
            },
        ));
    }

    /// See [`crate::WgpuRenderer::first_screen_pipelines`].
    #[cold]
    #[inline(never)]
    pub(crate) fn first_screen_pipelines(&self) -> Option<Vec<u8>> {
        self.recorder.first_screen_records(self.adapter_backend)
    }

    pub(crate) fn app_shader_compiler_active(&self) -> bool {
        self.compiler
            .is_paced_active(self.adapter_backend, &self.device)
    }

    /// One of an app shader's pipelines once built; `None` while `job`
    /// builds it, which the frame notes, or when the shader does not build.
    pub(super) fn app_shader_pipeline<'p, J>(
        &'p self,
        stats: &FrameStats,
        pipeline: &'p crate::scene_pass::ShaderPipeline,
        job: impl FnOnce() -> J,
    ) -> Option<&'p wgpu::RenderPipeline>
    where
        J: FnOnce() -> Option<wgpu::RenderPipeline> + CompilerSend + 'static,
    {
        if let Some(built) = pipeline.ready() {
            return built.as_ref();
        }
        let compiler = self.compiler.paced(self.adapter_backend, &self.device);
        let ready = pipeline.when_ready((&self.recorder, &compiler, self.adapter_backend), job);
        match ready {
            Some(built) => built.as_ref(),
            None => {
                self.note_placeholder(stats, PendingPipeline::optional_pending(pipeline.pending()));
                None
            }
        }
    }

    pub(super) fn image_pipeline_job(
        &self,
        blend_mode: BlendMode,
        variant: ImageVariant,
    ) -> impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.image_shader.clone();
        move || {
            create_image_pipeline(
                &device,
                cache.as_ref(),
                format,
                &shader,
                blend_mode,
                variant,
            )
        }
    }

    /// Queues the builds of the image pipelines `cmds` draw with that are
    /// missing on `lane` (see [`FixedPipeline::prefetch`]), handing
    /// `awaited` each still to land.
    pub(crate) fn prefetch_image_pipelines(
        &self,
        cmds: &[ImageDrawCmd],
        blend_mode: BlendMode,
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        let mut last = None;
        for cmd in cmds {
            let variant = ImageVariant {
                depth,
                alpha_mask: cmd.image.alpha_mask,
                rounded: cmd.clip.is_some(),
            };
            if last.replace(variant) == Some(variant) {
                continue;
            }
            if let Some(pending) = self.image_pipeline_resource(blend_mode, variant).prefetch(
                lane,
                &self.compiler,
                self.adapter_backend,
                || self.image_pipeline_job(blend_mode, variant),
            ) {
                awaited(pending);
            }
        }
    }

    /// Queues the builds of the glyph pipelines `cmds` draw with that are
    /// missing on `lane` (see [`FixedPipeline::prefetch`]), handing
    /// `awaited` each still to land.
    pub(crate) fn prefetch_glyph_pipelines(
        &self,
        cmds: &[GlyphDrawCmd],
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        let mut last = None;
        for cmd in cmds {
            let quads = cmd.quads();
            if last.replace(quads) == Some(quads) {
                continue;
            }
            if let Some(pending) = self.glyph_atlas_pipeline_resource(depth, quads).prefetch(
                lane,
                &self.compiler,
                self.adapter_backend,
                || self.glyph_atlas_pipeline_job(depth, quads),
            ) {
                awaited(pending);
            }
        }
    }

    /// Queues the build of the shadow pipeline on `lane` when it is missing
    /// (see [`FixedPipeline::prefetch`]), handing `awaited` the pipeline
    /// while it is still to land.
    pub(crate) fn prefetch_shadow_pipeline(
        &self,
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        if let Some(pending) = self.rrect_shadow_pipeline[depth.index()].prefetch(
            lane,
            &self.compiler,
            self.adapter_backend,
            || self.rrect_shadow_pipeline_job(depth),
        ) {
            awaited(pending);
        }
    }

    /// The image pipeline for a draw; while it compiles, the instant one for
    /// a source-over draw, else nothing: the draw is left out.
    pub(crate) fn image_pipeline(
        &self,
        stats: &FrameStats,
        blend_mode: BlendMode,
        variant: ImageVariant,
    ) -> FixedDraw<'_> {
        let own = self.image_pipeline_resource(blend_mode, variant);
        let job = || self.image_pipeline_job(blend_mode, variant);
        if let Some(pipeline) =
            own.when_ready(&self.recorder, &self.compiler, self.adapter_backend, job)
        {
            return FixedDraw::Own(pipeline);
        }
        match self.instant_stand_in(variant.depth) {
            Some(stand_in) if blend_mode == BlendMode::SrcOver => {
                self.note_instant(stats, PendingPipeline::fixed(own, PendingKind::Image));
                FixedDraw::Instant(stand_in)
            }
            _ => {
                self.note_placeholder(stats, PendingPipeline::fixed(own, PendingKind::Image));
                FixedDraw::LeftOut
            }
        }
    }

    // The instant pipeline for a pass with a depth buffer or not, once it is
    // built; none on the web, which builds every pipeline where it draws.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(unused_variables, reason = "no stand-ins")
    )]
    pub(crate) fn instant_stand_in(&self, depth: PassDepth) -> Option<InstantStandIn<'_>> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.instant.stand_in(depth);
        #[cfg(target_arch = "wasm32")]
        None
    }

    // When a pass with a depth buffer or not draws its shadows through the
    // instant pipeline, returns the pending shadow pipeline it stands in for.
    pub(crate) fn shadows_stand_in(&self, depth: PassDepth) -> Option<PendingPipeline> {
        let pipeline = &self.rrect_shadow_pipeline[depth.index()];
        let stand_in = self.instant_stand_in(depth).is_some()
            && !pipeline.ready_or_queue(&self.compiler, self.adapter_backend, || {
                self.rrect_shadow_pipeline_job(depth)
            });
        stand_in.then(|| PendingPipeline::fixed(pipeline, PendingKind::RRectShadow))
    }

    // Whether a pass with a depth buffer or not draws its turned glyphs with
    // their own pipeline, built or in the driver's cache; when it does not,
    // the pipeline is queued on the demand lane.
    pub(crate) fn turned_glyphs_ready(&self, depth: PassDepth) -> bool {
        self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Turned)
            .ready_or_queue(&self.compiler, self.adapter_backend, || {
                self.glyph_atlas_pipeline_job(depth, GlyphQuads::Turned)
            })
    }

    /// `pipeline` for a draw, or `None` while it compiles, noting the draw
    /// left out (see [`FixedPipeline::when_ready`]).
    pub(super) fn ready_or_left_out<'a, J>(
        &self,
        stats: &FrameStats,
        pipeline: &'a FixedPipeline,
        kind: PendingKind,
        job: impl FnOnce() -> J,
    ) -> Option<&'a wgpu::RenderPipeline>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        let ready = pipeline.when_ready(&self.recorder, &self.compiler, self.adapter_backend, job);
        if ready.is_none() {
            self.note_placeholder(stats, PendingPipeline::fixed(pipeline, kind));
        }
        ready
    }

    pub(super) fn glyph_atlas_pipeline_job(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.glyph_atlas_shader.clone();
        move || {
            create_glyph_atlas_pipeline(&device, cache.as_ref(), format, &shader, (depth, quads))
        }
    }

    /// The glyph pipeline for a pass with a depth buffer or not, drawing
    /// `quads`, or `None` while it compiles.
    pub(super) fn glyph_atlas_pipeline(
        &self,
        stats: &FrameStats,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> Option<&wgpu::RenderPipeline> {
        let resource = self.glyph_atlas_pipeline_resource(depth, quads);
        let ready =
            resource.when_ready(&self.recorder, &self.compiler, self.adapter_backend, || {
                self.glyph_atlas_pipeline_job(depth, quads)
            });
        // Quads on whole pixels draw the same through the plain pipeline
        // while their own compiles.
        let ready = ready.or_else(|| {
            (quads == GlyphQuads::Aligned).then_some(())?;
            self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Plain)
                .built()
        });
        if ready.is_none() {
            self.note_placeholder(stats, PendingPipeline::fixed(resource, PendingKind::Glyph));
        }
        ready
    }

    /// Queues, ahead of every other pipeline, what draws take while their
    /// own compile: see [`crate::instant_triangles`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn warm_instant_tier(
        &self,
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) {
        let lane = match first_screen {
            crate::pipeline_disk_cache::FirstScreenPipelines::Cold => CompileLane::StandIn,
            crate::pipeline_disk_cache::FirstScreenPipelines::Cached
            | crate::pipeline_disk_cache::FirstScreenPipelines::Compiled => CompileLane::Demanded,
        };
        let (compiler, backend) = (&self.compiler, self.adapter_backend);
        let (device, format) = (&self.device, self.composition_format);
        for depth in PassDepth::BOTH {
            // A launch's first frames draw without a depth buffer: the depth
            // twin never holds them.
            let lane = match depth {
                PassDepth::Off => lane,
                PassDepth::On => CompileLane::Demanded,
            };
            self.mesh_pipelines[depth.index()].queue(
                compiler,
                lane,
                backend,
                crate::mesh_fallback::mesh_pipeline_job(
                    device,
                    self.pipeline_cache.clone(),
                    format,
                    depth,
                ),
            );
        }
        // With a depth buffer it is built as passes may start laying
        // interiors first: see `demand_depth`.
        let depth = PassDepth::Off;
        self.instant.pipeline(depth).queue(
            compiler,
            lane,
            backend,
            self.instant
                .job(device, self.pipeline_cache.clone(), format, depth),
        );
        // Horizontal text draws through the glyph atlas pipelines with no
        // fallback stand-in; building them in the instant tier ensures key
        // labels and UI text appear immediately while runtime shaders compile
        // on hosts with one warm-up thread (such as iOS keyboard extensions).
        for quads in [GlyphQuads::Aligned, GlyphQuads::Plain] {
            self.glyph_atlas_pipeline_resource(depth, quads).queue(
                compiler,
                lane,
                backend,
                self.glyph_atlas_pipeline_job(depth, quads),
            );
        }
    }

    pub(super) fn rrect_shadow_pipeline_job(
        &self,
        depth: PassDepth,
    ) -> impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.rrect_shadow_shader.clone();
        move || create_rrect_shadow_pipeline(&device, cache.as_ref(), format, &shader, depth)
    }

    pub(super) fn rrect_shadow_pipeline_ready(
        &self,
        stats: &FrameStats,
        depth: PassDepth,
    ) -> Option<&wgpu::RenderPipeline> {
        self.ready_or_left_out(
            stats,
            &self.rrect_shadow_pipeline[depth.index()],
            PendingKind::RRectShadow,
            || self.rrect_shadow_pipeline_job(depth),
        )
    }

    pub(super) fn glyph_atlas_pipeline_resource(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> &FixedPipeline {
        let kind = match quads {
            GlyphQuads::Plain => 0,
            GlyphQuads::Aligned => 1,
            GlyphQuads::Turned => 2,
        };
        &self.glyph_atlas_pipeline[depth.index() + 2 * kind]
    }

    /// The fallback pipeline for a pass with a depth buffer or not, once it
    /// is built; none on the web, which leaves every fallback out of its
    /// build.
    #[cfg_attr(target_arch = "wasm32", expect(unused_variables, reason = "no meshes"))]
    pub(super) fn mesh_pipeline(&self, depth: PassDepth) -> Option<&wgpu::RenderPipeline> {
        #[cfg(not(target_arch = "wasm32"))]
        return self.mesh_pipelines[depth.index()].built();
        #[cfg(target_arch = "wasm32")]
        None
    }

    /// Lays out as fallback triangles the run draws of `draws` in `range`
    /// whose shape pipelines still compile, each record of `tables` placed
    /// by `placement`.
    pub(super) fn mesh_unready(
        &self,
        draws: &[RunDrawCall],
        range: std::ops::Range<usize>,
        tables: crate::mesh_fallback::MeshRecords<'_>,
        placement: &dyn Fn(
            &cranpose_ui_graphics::ShapeRecordBody,
        ) -> Option<crate::mesh_fallback::MeshPlacement>,
        target: crate::mesh_fallback::MeshTarget,
        meshes: &mut crate::mesh_fallback::PassMeshes,
    ) {
        for index in range {
            let Some(draw) = draws.get(index) else {
                continue;
            };
            if self.shape_pipelines.get(draw.key).is_some() {
                continue;
            }
            let indices =
                meshes
                    .builder
                    .push_records(tables, draw.records.clone(), placement, target);
            meshes.set(index, indices);
        }
    }

    // Notes a kept shader output left to the fill of a later frame: a
    // stand-in that frame replaces, as if a pipeline it waited for landed.
    pub(crate) fn note_deferred_fill(&self, stats: &FrameStats, deferral: Deferral) {
        self.note_placeholder(stats, PendingPipeline::deferred_fill());
        if self.stand_ins.deferred.get() != Some(Deferral::NextFrame) {
            self.stand_ins.deferred.set(Some(deferral));
        }
    }

    /// Notes an effect drawn as its placeholder, or a draw left out, while
    /// its pipelines compile, and waits for the next one to land.
    pub(crate) fn note_placeholder(&self, stats: &FrameStats, dep: PendingPipeline) {
        stats
            .placeholder_draws
            .set(stats.placeholder_draws.get() + 1);
        self.await_landing(dep);
    }

    // Notes a placeholder whose pending pipelines were already recorded
    // individually (such as an effect waiting on multiple pipelines or a
    // skipped composite recorded by `EffectRenderer`).
    pub(crate) fn note_placeholder_deps(&self, stats: &FrameStats, deps: &[PendingPipeline]) {
        stats
            .placeholder_draws
            .set(stats.placeholder_draws.get() + 1);
        self.stand_ins.note_many(deps);
        self.await_landing_over_stand_ins();
    }

    // Notes a cached entry that still holds interim pixels while its awaited
    // pipelines compile so parent layers inherit its dependencies and the
    // frame still awaits those pipelines.
    pub(crate) fn note_interim_read(
        &self,
        stats: &FrameStats,
        deps: &[PendingPipeline],
        pixels: u64,
    ) {
        self.stand_ins.note_many(deps);
        stats
            .kept_stand_in_pixels
            .set(stats.kept_stand_in_pixels.get().saturating_add(pixels));
        self.await_landing_over_stand_ins();
    }

    // Notes composites skipped by `EffectRenderer` after `render_graph`
    // finished (their pending pipelines were recorded during the pass).
    pub(crate) fn note_skipped_composite(&self, stats: &FrameStats) {
        stats
            .placeholder_draws
            .set(stats.placeholder_draws.get() + 1);
        self.await_landing_over_stand_ins();
    }

    // Lays a pass's turned glyphs as instant triangles while their pipeline
    // for `depth` compiles and the instant one is built.
    pub(crate) fn lay_turned_glyphs(
        &self,
        depth: PassDepth,
        glyphs: &GlyphInstances,
        instant: &mut InstantTriangles,
    ) {
        if !glyphs.turned.is_empty()
            && self.instant_stand_in(depth).is_some()
            && !self.turned_glyphs_ready(depth)
        {
            instant.lay_turned_glyphs(glyphs.turned.iter().map(TurnedGlyph::instant_corners));
        }
    }

    // Draws `draw`'s instant triangles of `buffers` in a pass `frame`, under
    // the viewport slot `uniforms` holds for it.
    pub(crate) fn draw_instant(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        (frame, draw): (PassFrame, &InstantDraw<'_>),
        buffers: Option<&InstantBuffers>,
        (uniforms, stats): (&ViewportUniforms, &FrameStats),
    ) -> Result<(), String> {
        if draw.indices.is_empty() {
            return Ok(());
        }
        let stand_in = self
            .instant_stand_in(frame.depth)
            .ok_or_else(|| "instant draw without the instant pipeline".to_string())?;
        let buffers = buffers.ok_or_else(|| "instant draw without its triangles".to_string())?;
        let (x, y, width, height) = frame.scissor(draw.scissor);
        pass.set_scissor_rect(x, y, width, height);
        uniforms.bind(pass, draw.uniform_slot)?;
        let texture = (draw.texture, draw.texels);
        stand_in.draw(pass, buffers, texture, draw.indices.clone());
        self.note_instant(stats, draw.waiting.clone());
        Ok(())
    }

    // Notes a draw that took the instant pipeline while its own compiles,
    // and waits for the next pipeline to land.
    pub(crate) fn note_instant(&self, stats: &FrameStats, dep: PendingPipeline) {
        stats.instant_draws.set(stats.instant_draws.get() + 1);
        self.await_landing(dep);
    }

    /// Notes a shape drawn as fallback triangles while its pipeline
    /// compiles, and waits for the next one to land.
    pub(super) fn note_mesh_fallback(&self, stats: &FrameStats, dep: PendingPipeline) {
        stats
            .shape_pipeline_fallback_draws
            .set(stats.shape_pipeline_fallback_draws.get() + 1);
        self.await_landing(dep);
    }

    fn pending_shape(&self, key: super::ShapePipelineKey) -> PendingPipeline {
        self.shape_pipelines
            .pending(key)
            .map_or_else(PendingPipeline::any_landing, |pending| {
                PendingPipeline::shape(key, pending)
            })
    }

    pub(super) fn note_shape_placeholder(&self, stats: &FrameStats, key: super::ShapePipelineKey) {
        self.note_placeholder(stats, self.pending_shape(key));
    }

    pub(super) fn note_shape_fallback(&self, stats: &FrameStats, key: super::ShapePipelineKey) {
        self.note_mesh_fallback(stats, self.pending_shape(key));
    }

    pub(super) fn note_turned_glyph(&self, stats: &FrameStats, depth: PassDepth) {
        let turned = self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Turned);
        self.note_instant(stats, PendingPipeline::fixed(turned, PendingKind::Glyph));
    }

    /// Asks for the frame after the next pipeline lands: this one drew
    /// something in place of what that pipeline draws.
    fn await_landing(&self, dep: PendingPipeline) {
        self.stand_ins.note(dep);
        self.await_landing_over_stand_ins();
    }

    // Asks for the frame after the next pipeline lands: this frame's image
    // shows stand-ins, which that frame draws again.
    pub(crate) fn await_landing_over_stand_ins(&self) {
        self.drew_placeholder.set(true);
        self.recorder.hold_first_screen();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(landing) = &self.landing {
            landing.await_since(self.built_at_frame_start);
        }
    }

    /// Whether a frame must follow to replace a placeholder: a pipeline it
    /// waited for landed, or, with nothing to wake the app when one does,
    /// this frame drew one.
    pub(super) fn placeholder_awaits_frame(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(landing) = &self.landing {
                return landing.landed()
                    || self.stand_ins.deferred.get() == Some(Deferral::NextFrame)
                    || (self.drew_placeholder.get() && !landing.has_wake());
            }
            self.drew_placeholder.get()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.stand_ins.deferred.get() == Some(Deferral::NextFrame)
                || (self.drew_placeholder.get() && self.landings() != self.built_at_frame_start)
        }
    }

    /// Whether the last frame drew a placeholder and pipelines are still
    /// compiling, so its picture is not final yet.
    pub(crate) fn awaits_pipelines(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(landing) = &self.landing {
            return self.drew_placeholder.get() && landing.in_flight();
        }
        self.drew_placeholder.get()
    }

    // The bindings of a texture of `format` pixels, nearest and linear.
    pub(super) fn image_bind_groups(
        &self,
        view: &wgpu::TextureView,
        format: ImagePixelFormat,
    ) -> ImageBindGroups {
        ImageBindGroups {
            alpha_mask: matches!(format, ImagePixelFormat::Alpha8 { .. }),
            nearest: self.image_bind_group(view, &self.image_nearest_sampler),
            linear: self.image_bind_group(view, &self.image_linear_sampler),
        }
    }

    fn image_bind_group(
        &self,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Image Texture Bind Group"),
            layout: &self.image_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FixedWarmUp {
    FirstScreen,
    FirstScreenCached,
    AllRecorded,
}

#[cfg(not(target_arch = "wasm32"))]
impl FixedWarmUp {
    pub(super) fn for_first_screen(
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) -> Self {
        if first_screen == crate::pipeline_disk_cache::FirstScreenPipelines::Cached {
            Self::FirstScreenCached
        } else {
            Self::FirstScreen
        }
    }
}
