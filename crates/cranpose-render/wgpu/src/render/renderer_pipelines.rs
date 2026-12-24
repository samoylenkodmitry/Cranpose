//! The renderer's pipelines: the shape, image, glyph, shadow and mesh
//! pipelines with their shaders, layouts and samplers, the pipeline cache,
//! and the compiler and recorder that build and remember them.

use std::{cell::Cell, sync::Arc};

use cranpose_ui_graphics::{BlendMode, ImagePixelFormat};

use super::{
    CompileLane, CompilerSend, FixedPipeline, GlyphDrawCmd, GlyphQuads, ImageBindGroups,
    ImageDrawCmd, ImageVariant, PassDepth, PassFrame, Pending, ShapePipelines, SharedShader,
    ViewportUniforms, create_glyph_atlas_pipeline, create_image_pipeline,
};
pub(crate) use crate::pending_pipelines::StandIns;
use crate::{
    draw_pass::TrackedPass,
    fill_budget::Deferral,
    fixed_pipeline::FixedPipelineJob,
    frame_packet::SceneMotion,
    gpu_stats::FrameStats,
    instant_triangles::{InstantBlend, InstantBuffers, InstantDraw, InstantStandIn},
    mesh_fallback::MeshBlend,
    pending_pipelines::{FrameLanding, PendingKind, PendingPipeline},
    pipeline_compiler::{PipelineCompiler, SceneBuilds},
    rrect_shadow::create_rrect_shadow_pipeline,
    run_store::{ArcTrig, RunDrawCall},
    shaders,
    shape_pipelines::PipelineDemand,
};

pub(super) const RRECT_SHADOW_PIPELINES: [&str; 2] = ["shadow/rrect", "shadow/rrect/depth"];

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
    pub(crate) device_cache: Arc<crate::device_pipeline_cache::DevicePipelineCache>,
    /// The pipelines recent launches of another build drew with, built once
    /// this renderer's first frame is drawn.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) recent_after_update: Option<Arc<crate::pipeline_records::PipelineRecords>>,
    /// What this renderer draws with, for the next launches.
    pub(crate) recorder: crate::pipeline_recorder::PipelineRecorder,
    /// The background compiler, which builds a pass's missing pipelines side
    /// by side.
    pub(crate) compiler: PipelineCompiler,
    // The same for the pipelines that a scene's surfaces draw with.
    pub(crate) scenes: SceneBuilds,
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
    pub(crate) image_pipelines: [[FixedPipeline; 8]; 3],
    /// Indexed by depth, then turned: see [`Self::glyph_atlas_pipeline`].
    pub(crate) glyph_atlas_pipeline: [FixedPipeline; 6],
    /// Round rect shadow pipelines without and with a depth buffer.
    pub(crate) rrect_shadow_pipeline: [FixedPipeline; 2],
    /// The pipelines shape draws take while their own compile, for each
    /// [`MeshBlend`] without and with a depth buffer (see
    /// [`crate::mesh_fallback`]). The web's frames build their shape
    /// pipelines, or stand one in.
    pub(crate) mesh_pipelines: [FixedPipeline; 4],
    pub(crate) instant: Option<crate::instant_triangles::InstantPipelines>,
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
        draws
            .get(range)
            .is_some_and(|draws| draws.iter().any(|draw| !self.draws_with_own_pipeline(draw)))
    }

    fn draws_with_own_pipeline(&self, draw: &RunDrawCall) -> bool {
        draw.arc_trig == ArcTrig::Written && self.shape_pipelines.get(draw.key).is_some()
    }

    /// See [`crate::WgpuRenderer::compile_pipelines_in_background`].
    pub(crate) fn compile_pipelines_in_background(&mut self) {
        self.shape_pipelines.build_in_background();
        #[cfg(target_arch = "wasm32")]
        {
            let first = !self.compiler.is_compiling_in_background();
            self.compiler.compile_in_background();
            if first
                && self.adapter_backend == wgpu::Backend::BrowserWebGpu
                && !self.device.serializes_background_compiles()
            {
                self.queue_instant_stand_in(PassDepth::Off, InstantBlend::SrcOver);
                self.queue_mesh_stand_in(PassDepth::Off, MeshBlend::Paint);
            }
        }
    }

    pub(crate) fn end_frame(&mut self, scene_motion: SceneMotion) {
        self.shape_pipelines.build_wanted();
        let scene_motion = self.scenes.end_frame(scene_motion);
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
        let built = self
            .landing
            .as_ref()
            .map_or(0, |landing| landing.visible_built());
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
            let deferred_due = deferred.is_due();
            let Some(landing) = &self.landing else {
                return FrameLanding {
                    any_landed: deferred_due,
                    deferred,
                    live_epoch: 1,
                };
            };
            let current = landing.visible_built();
            let kept = self.stand_ins.kept();
            if let Some(cap) = culled_landings
                && cap < current
            {
                let next = cap.max(self.built_at_frame_start);
                let built_landed =
                    std::mem::replace(&mut self.built_at_frame_start, next) != next && kept;
                let live_epoch = self.live_epoch_for(kept);
                return FrameLanding {
                    any_landed: deferred_due | built_landed,
                    deferred,
                    live_epoch,
                };
            }
            // Read `take_landed` before `visible_built`, and `live_epoch` after `visible_built`:
            // `rollback_failed_spawns` advances `epoch_state` before `abandon_without_wake`
            // bumps `built` and sets `landed`, so observing either guarantees the new epoch.
            let landed = landing.take_landed();
            let built = landing.visible_built();
            let live_epoch = self.live_epoch_for(kept);
            let next = match culled_landings {
                Some(cap) => built.min(cap).max(self.built_at_frame_start),
                None => built,
            };
            if next < built && !landing.barrier_active() {
                landing.await_since(next);
            }
            let built_landed =
                std::mem::replace(&mut self.built_at_frame_start, next) != next && kept;
            let epoch_changed =
                kept && next == built && self.stand_ins.advance_live_epoch(live_epoch);
            FrameLanding {
                any_landed: (next == built && landed) | deferred_due | built_landed | epoch_changed,
                deferred,
                live_epoch,
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = culled_landings;
            let deferred = self.stand_ins.take_deferred();
            let landings = self.landings();
            let started = std::mem::replace(&mut self.built_at_frame_start, landings);
            FrameLanding {
                any_landed: (started != landings && self.stand_ins.kept()) || deferred.is_due(),
                deferred,
                live_epoch: 1,
            }
        }
    }

    // The count of landings for the frame about to be built, with the
    // specialized shape pipelines and the paced WebGL build that landed since
    // the last look counted.
    pub(crate) fn count_landings(&mut self) -> u64 {
        #[cfg(target_arch = "wasm32")]
        self.compiler.land_paced_build(&self.device);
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

    pub(crate) fn ensure_run_pipelines(&mut self, pipelines: &mut PipelineDemand) {
        let mut queued = [false; MeshBlend::ALL.len()];
        pipelines.take_each(|key| {
            if self.shape_pipelines.ensure(key) {
                queued[MeshBlend::of(key.blend_mode) as usize] = true;
            }
        });
        for blend in MeshBlend::ALL {
            if queued[blend as usize] {
                self.queue_mesh_stand_in(PassDepth::Off, blend);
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
        let pipelines = &self.image_pipelines[InstantBlend::of(blend_mode).index()];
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
        awaited.extend(
            keys.keys()
                .filter_map(|key| self.shape_pipelines.demand(key)),
        );
        let (depth, lane) = (PassDepth::On, CompileLane::Demanded);
        let aligned = self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Aligned);
        awaited.extend(
            aligned.prefetch(lane, &self.compiler, self.adapter_backend, || {
                self.glyph_atlas_pipeline_job(depth, GlyphQuads::Aligned)
            }),
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            for blend in MeshBlend::ALL {
                if self.blends_triangles(blend) {
                    awaited.extend(self.mesh_resource(depth, blend).prefetch(
                        lane,
                        &self.compiler,
                        self.adapter_backend,
                        || self.mesh_pipeline_job(depth, blend),
                    ));
                }
            }
            if let Some(instant) = &self.instant {
                for blend in InstantBlend::ALL {
                    if blend != InstantBlend::SrcOver
                        && !instant.pipeline(PassDepth::Off, blend).is_queued_or_built()
                    {
                        continue;
                    }
                    awaited.extend(instant.pipeline(PassDepth::On, blend).prefetch(
                        CompileLane::Demanded,
                        &self.compiler,
                        self.adapter_backend,
                        || {
                            let cache = self.pipeline_cache.clone();
                            instant.job(
                                &self.device,
                                cache,
                                self.composition_format,
                                (PassDepth::On, blend),
                            )
                        },
                    ));
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            for blend in MeshBlend::ALL {
                if self.blends_triangles(blend) {
                    self.queue_mesh_stand_in(depth, blend);
                }
            }
            for blend in InstantBlend::ALL {
                let active = blend == InstantBlend::SrcOver
                    || self
                        .instant
                        .as_ref()
                        .is_some_and(|i| i.pipeline(PassDepth::Off, blend).is_queued_or_built());
                if active {
                    self.queue_instant_stand_in(PassDepth::On, blend);
                }
            }
        }
    }

    /// See [`crate::WgpuRenderer::first_screen_pipelines`].
    #[cold]
    #[inline(never)]
    pub(crate) fn first_screen_pipelines(&self) -> Option<Vec<u8>> {
        self.recorder.first_screen_records(self.adapter_backend)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn visited_pipelines(&self, existing: &[u8]) -> Option<Vec<u8>> {
        self.recorder
            .visited_records(self.adapter_backend, existing)
    }

    pub(crate) fn pipeline_record_revision(&self) -> u64 {
        self.recorder.revision()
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
        let builds = (&self.recorder, self.scenes.compiler(), self.adapter_backend);
        match pipeline.when_ready(builds, job) {
            Some(built) => built.as_ref(),
            None => {
                self.scenes.note_left_out();
                self.note_placeholder(stats, PendingPipeline::optional_pending(pipeline.pending()));
                None
            }
        }
    }

    pub(super) fn image_pipeline_job(
        &self,
        blend_mode: BlendMode,
        variant: ImageVariant,
    ) -> FixedPipelineJob {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.image_shader.clone();
        Box::new(move || {
            create_image_pipeline(
                &device,
                cache.as_ref(),
                format,
                &shader,
                blend_mode,
                variant,
            )
        })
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

    // Queues the builds of the glyph pipelines `cmds` draw with that are
    // missing on `lane`, handing `awaited` each still to land.
    pub(crate) fn prefetch_glyph_pipelines(
        &self,
        cmds: &[GlyphDrawCmd],
        request: (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        self.prefetch_glyph_quads(cmds.iter().map(GlyphDrawCmd::quads), request, awaited);
    }

    pub(crate) fn prefetch_glyph_quads(
        &self,
        quads: impl Iterator<Item = GlyphQuads>,
        (depth, lane): (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        let mut last = None;
        for quads in quads {
            if last.replace(quads) == Some(quads) {
                continue;
            }
            let quad_lane = self.glyph_lane(depth, quads, lane);
            if let Some(pending) = self.glyph_atlas_pipeline_resource(depth, quads).prefetch(
                quad_lane,
                &self.compiler,
                self.adapter_backend,
                || self.glyph_atlas_pipeline_job(depth, quads),
            ) {
                awaited(pending);
            }
        }
    }

    // Queues the build of the shadow pipeline on `lane` when it is missing,
    // handing `awaited` the pipeline while it is still to land.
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

    /// Returns the image pipeline or its matching instant stand-in until the
    /// compile finishes; queues that stand-in lazily when absent.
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
        let blend = InstantBlend::of(blend_mode);
        match self.instant_stand_in(variant.depth, blend) {
            Some(stand_in) => {
                self.note_instant(stats, PendingPipeline::fixed(own, PendingKind::Image));
                FixedDraw::Instant(stand_in)
            }
            None => {
                self.queue_instant_stand_in(variant.depth, blend);
                self.note_placeholder(stats, PendingPipeline::fixed(own, PendingKind::Image));
                FixedDraw::LeftOut
            }
        }
    }

    // The instant pipeline for `depth` and `blend` once built; none on WebGL2.
    pub(crate) fn instant_stand_in(
        &self,
        depth: PassDepth,
        blend: InstantBlend,
    ) -> Option<InstantStandIn<'_>> {
        self.instant.as_ref()?.stand_in(depth, blend)
    }

    pub(crate) fn has_instant_stand_in(&self, depth: PassDepth, blend: InstantBlend) -> bool {
        self.instant
            .as_ref()
            .is_some_and(|instant| instant.is_ready(depth, blend))
    }

    // Returns the pending shadow pipeline when shadows draw through the instant stand-in.
    #[inline]
    pub(crate) fn shadows_stand_in(&self, depth: PassDepth) -> Option<PendingPipeline> {
        let pipeline = &self.rrect_shadow_pipeline[depth.index()];
        let stand_in = self.has_instant_stand_in(depth, InstantBlend::SrcOver)
            && !pipeline.ready_or_queue(&self.compiler, self.adapter_backend, || {
                self.rrect_shadow_pipeline_job(depth)
            });
        stand_in.then(|| {
            pipeline.note_drawn(&self.recorder);
            PendingPipeline::fixed(pipeline, PendingKind::RRectShadow)
        })
    }

    // `pipeline` for a draw of a scene, or `None` while it compiles.
    pub(super) fn scene_ready_or_left_out<'a>(
        &self,
        stats: &FrameStats,
        pipeline: &'a FixedPipeline,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<&'a wgpu::RenderPipeline> {
        let compiler = self.scenes.compiler();
        let ready = self.ready_or_left_out((stats, compiler), pipeline, PendingKind::Other, job);
        if ready.is_none() {
            self.scenes.note_left_out();
        }
        ready
    }

    /// `pipeline` for a draw, or `None` while `compiler` builds it, noting the draw
    /// left out (see [`FixedPipeline::when_ready`]).
    fn ready_or_left_out<'a>(
        &self,
        (stats, compiler): (&FrameStats, &PipelineCompiler),
        pipeline: &'a FixedPipeline,
        kind: PendingKind,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<&'a wgpu::RenderPipeline> {
        let ready = pipeline.when_ready(&self.recorder, compiler, self.adapter_backend, job);
        if ready.is_none() {
            self.note_placeholder(stats, PendingPipeline::fixed(pipeline, kind));
        }
        ready
    }

    pub(super) fn glyph_atlas_pipeline_job(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> FixedPipelineJob {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.glyph_atlas_shader.clone();
        Box::new(move || {
            create_glyph_atlas_pipeline(&device, cache.as_ref(), format, &shader, (depth, quads))
        })
    }

    // The glyph pipeline for `depth` and `quads`, or `None` while compiling.
    #[inline]
    pub(crate) fn glyph_atlas_pipeline(
        &self,
        stats: &FrameStats,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> Option<&wgpu::RenderPipeline> {
        let resource = self.glyph_atlas_pipeline_resource(depth, quads);
        let lane = self.glyph_lane(depth, quads, CompileLane::Demanded);
        let ready = resource.when_ready_on_lane(
            &self.recorder,
            &self.compiler,
            lane,
            self.adapter_backend,
            || self.glyph_atlas_pipeline_job(depth, quads),
        );
        // Quads on whole pixels draw the same through the plain pipeline
        // while their own compiles.
        let ready = ready.or_else(|| {
            (quads == GlyphQuads::Aligned).then_some(())?;
            let plain = self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Plain);
            (!self.compiler.holds_pipeline(plain.slot_addr()))
                .then(|| plain.built())
                .flatten()
        });
        if ready.is_none() {
            if depth == PassDepth::Off {
                self.queue_instant_stand_in(PassDepth::Off, InstantBlend::SrcOver);
            }
            self.note_placeholder(stats, PendingPipeline::fixed(resource, PendingKind::Glyph));
        }
        ready
    }

    pub(super) fn rrect_shadow_pipeline_job(&self, depth: PassDepth) -> FixedPipelineJob {
        let device = Arc::clone(&self.device);
        let cache = self.pipeline_cache.clone();
        let format = self.composition_format;
        let shader = self.rrect_shadow_shader.clone();
        Box::new(move || {
            create_rrect_shadow_pipeline(&device, cache.as_ref(), format, &shader, depth)
        })
    }

    pub(super) fn rrect_shadow_pipeline_ready(
        &self,
        stats: &FrameStats,
        depth: PassDepth,
    ) -> Option<&wgpu::RenderPipeline> {
        let ready = self.ready_or_left_out(
            (stats, &self.compiler),
            &self.rrect_shadow_pipeline[depth.index()],
            PendingKind::RRectShadow,
            || self.rrect_shadow_pipeline_job(depth),
        );
        if ready.is_none() && depth == PassDepth::Off {
            self.queue_instant_stand_in(PassDepth::Off, InstantBlend::SrcOver);
        }
        ready
    }

    pub(crate) fn glyph_atlas_pipeline_resource(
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
    pub(super) fn mesh_pipeline(
        &self,
        depth: PassDepth,
        blend: MeshBlend,
    ) -> Option<&wgpu::RenderPipeline> {
        self.mesh_resource(depth, blend).built()
    }

    // Whether passes stand in triangles at all: those that erase come after
    // those that paint.
    pub(super) fn draws_triangles(&self, depth: PassDepth) -> bool {
        self.mesh_pipeline(depth, MeshBlend::Paint).is_some()
    }

    pub(super) fn mesh_resource(&self, depth: PassDepth, blend: MeshBlend) -> &FixedPipeline {
        &self.mesh_pipelines[blend.slot(depth)]
    }

    // Lays out as fallback triangles the run draws of `draws` in `range`
    // whose shape pipelines still compile, each record of `tables` placed by
    // `placement`. Out of line: a launch with its pipelines draws none.
    #[inline(never)]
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
            if self.draws_with_own_pipeline(draw) {
                continue;
            }
            let laid = meshes
                .builder
                .push_records(tables, draw.records.clone(), placement, target);
            // Left out until its pipeline lands: painted over what it
            // replaces, a translucent shape would show it.
            if draw.key.blend_mode == BlendMode::Src && !laid.opaque {
                continue;
            }
            meshes.set(index, laid.indices);
        }
    }

    // Notes a kept shader output left to the fill of a later frame: a
    // stand-in that frame replaces, as if a pipeline it waited for landed.
    pub(crate) fn note_deferred_fill(&self, stats: &FrameStats, deferral: Deferral) {
        let target = self.stand_ins.next_deferral();
        self.note_placeholder(stats, PendingPipeline::deferred_fill(target));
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

    // Draws `draw`'s instant triangles of `buffers` in a pass `frame`, under
    // the viewport slot `uniforms` holds for it.
    pub(crate) fn draw_instant(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        (frame, draw, texture): (PassFrame, &InstantDraw, Option<&wgpu::BindGroup>),
        buffers: Option<&InstantBuffers>,
        (uniforms, stats): (&ViewportUniforms, &FrameStats),
    ) -> Result<(), String> {
        if draw.indices.is_empty() {
            return Ok(());
        }
        let stand_in = self
            .instant_stand_in(frame.depth, draw.blend)
            .ok_or_else(|| "instant draw without the instant pipeline".to_string())?;
        let buffers = buffers.ok_or_else(|| "instant draw without its triangles".to_string())?;
        let (x, y, width, height) = frame.scissor(draw.scissor);
        pass.set_scissor_rect(x, y, width, height);
        uniforms.bind(pass, draw.uniform_slot)?;
        stand_in.draw(pass, buffers, (texture, draw.texels), draw.indices.clone());
        self.note_instant(stats, draw.waiting.clone());
        Ok(())
    }

    // Notes a draw that took the instant pipeline while its own compiles,
    // and waits for the next pipeline to land.
    pub(crate) fn note_instant(&self, stats: &FrameStats, dep: PendingPipeline) {
        stats.instant_draws.set(stats.instant_draws.get() + 1);
        self.await_landing(dep.stood_in());
    }

    /// Notes a shape drawn as fallback triangles while its pipeline
    /// compiles, and waits for the next one to land.
    pub(super) fn note_mesh_fallback(&self, stats: &FrameStats, dep: PendingPipeline) {
        stats
            .shape_pipeline_fallback_draws
            .set(stats.shape_pipeline_fallback_draws.get() + 1);
        self.await_landing(dep.stood_in());
    }

    // What a run draw that stands in for its shape pipeline waits for: that
    // pipeline, the fill `trig` of its arcs, or both.
    pub(super) fn pending_run_draw(
        &self,
        key: super::ShapePipelineKey,
        trig: Option<Pending<wgpu::ComputePipeline>>,
    ) -> PendingPipeline {
        let trig = trig.map(PendingPipeline::Trig);
        if self.shape_pipelines.get(key).is_some()
            && let Some(trig) = trig
        {
            return trig;
        }
        if let Some(trig) = trig {
            self.await_landing(trig);
        }
        self.shape_pipelines
            .pending(key)
            .map_or_else(PendingPipeline::any_landing, |pending| {
                PendingPipeline::shape(key, pending)
            })
    }

    pub(super) fn note_glyph_stand_in(
        &self,
        stats: &FrameStats,
        depth: PassDepth,
        quads: GlyphQuads,
    ) {
        let resource = self.glyph_atlas_pipeline_resource(depth, quads);
        resource.note_drawn(&self.recorder);
        self.note_instant(stats, PendingPipeline::fixed(resource, PendingKind::Glyph));
    }

    /// Asks for the frame after the next pipeline lands: this one drew
    /// something in place of what that pipeline draws.
    fn await_landing(&self, dep: PendingPipeline) {
        self.stand_ins.note(dep);
        self.await_landing_over_stand_ins();
    }

    pub(super) fn deferred_fill_due(&self, warmup_due_in: Option<web_time::Duration>) -> bool {
        self.stand_ins.deferred.get() == Some(Deferral::NextFrame)
            || warmup_due_in == Some(web_time::Duration::ZERO)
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
                    || (self.drew_placeholder.get()
                        && !landing.has_wake()
                        && !landing.waits_in_vain());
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
            return self.drew_placeholder.get() && landing.unsettled();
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FixedWarmUp {
    #[cfg(not(target_arch = "wasm32"))]
    FirstScreenDepth(PassDepth),
    AllRecorded,
}
