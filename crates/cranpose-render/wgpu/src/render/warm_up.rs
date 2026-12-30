use cranpose_ui_graphics::BlendMode;

use super::renderer_pipelines::FixedWarmUp;
#[cfg(not(target_arch = "wasm32"))]
use crate::render::ShapeDepth;
use crate::{
    draw_pass::TrackedPass,
    fixed_pipeline::{FixedPipeline, FixedPipelineJobFactory},
    instant_triangles::{InstantBlend, InstantGlyphs, InstantTriangles, LayerStandIn},
    mesh_fallback::MeshBlend,
    pipeline_compiler::CompileLane,
    render::{
        GlyphDrawCmd, GlyphInstances, GlyphKind, GlyphQuads, GlyphQuadsSet, GpuRenderer,
        ImageVariant, PassDepth, RendererPipelines, TurnedGlyph,
    },
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "pipeline warm-ups and glyph stand-in dispatch live in warm_up"
)]
impl GpuRenderer {
    pub(super) fn glyph_pipeline_or_stand_in<'a>(
        &'a self,
        pass: &mut TrackedPass<'_, '_>,
        (uniform_slot, depth, quads): (usize, PassDepth, GlyphQuads),
        stand_in: Option<(InstantGlyphs<'_>, std::ops::Range<u32>)>,
    ) -> Result<Option<&'a wgpu::RenderPipeline>, String> {
        // The pass laid the glyphs of quads whose pipeline was not built,
        // and draws them so even when that pipeline lands as it encodes.
        if let Some((laid, instances)) = stand_in {
            self.viewport_uniforms.bind(pass, uniform_slot)?;
            laid.draw(pass, instances);
            self.pipelines
                .note_glyph_stand_in(&self.frame_stats, depth, quads);
            return Ok(None);
        }
        if let Some(own) = self.pipelines.built_glyph_atlas_pipeline(depth, quads) {
            // A pipeline built ahead, at setup or by a prefetch, draws with
            // no ask that would note it for the next launches.
            self.pipelines
                .glyph_atlas_pipeline_resource(depth, quads)
                .note_drawn(&self.pipelines.recorder);
            return Ok(Some(own));
        }
        Ok(self
            .pipelines
            .glyph_atlas_pipeline(&self.frame_stats, depth, quads))
    }

    // Prepares the instant tier and the pipelines the last launch's recorded
    // first screen drew with; with no record, the first scene names them.
    #[cfg(not(target_arch = "wasm32"))]
    fn warm_first_screen(
        &mut self,
        records: &crate::pipeline_records::PipelineRecords,
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) {
        self.pipelines.warm_instant_tier(records, first_screen);
        if first_screen.uses_driver_cache() && !records.shaders.is_empty() {
            self.effect_renderer.trust_cached_shaders(records);
        }
        if !records.has_first_screen() {
            return self.warm_unrecorded_first_screen(records);
        }
        // Queue Frame 0's `PassDepth::Off` pipelines ahead of `PassDepth::On`
        // depth-gate pipelines. On `Cached` launches, put fast precompiled fixed
        // pipelines ahead of shapes; on `Compiled`, keep shapes first (#3307).
        if first_screen.uses_driver_cache() {
            if !records.fixed.is_empty() {
                self.warm_fixed_pipelines(records, FixedWarmUp::FirstScreenDepth(PassDepth::Off));
            }
            let compiler = self.effect_renderer.compiler();
            for key in
                first_screen_shape_pipeline_keys(records).filter(|key| key.depth == ShapeDepth::Off)
            {
                self.pipelines.shape_pipelines.warm_with(key, compiler);
            }
        } else {
            let compiler = self.effect_renderer.compiler();
            for key in
                first_screen_shape_pipeline_keys(records).filter(|key| key.depth == ShapeDepth::Off)
            {
                self.pipelines.shape_pipelines.warm_with(key, compiler);
            }
            if !records.fixed.is_empty() {
                self.warm_fixed_pipelines(records, FixedWarmUp::FirstScreenDepth(PassDepth::Off));
            }
        }
        let has_unwarmed_shaders = self.effect_renderer.warm_first_screen_shaders(records);
        self.text.glyph_atlas.prepare_for_first_screen(records);
        if !records.fixed.is_empty() {
            self.warm_fixed_pipelines(records, FixedWarmUp::FirstScreenDepth(PassDepth::On));
        }
        let compiler = self.effect_renderer.compiler();
        for key in
            first_screen_shape_pipeline_keys(records).filter(|key| key.depth != ShapeDepth::Off)
        {
            self.pipelines.shape_pipelines.warm_with(key, compiler);
        }
        if first_screen.uses_driver_cache() {
            self.pipelines.queue_instant_on_lane(
                PassDepth::Off,
                InstantBlend::SrcOver,
                CompileLane::WarmUp,
            );
        } else if first_screen == crate::pipeline_disk_cache::FirstScreenPipelines::Compiled
            && (self.pipelines.compiling() || has_unwarmed_shaders)
        {
            // Keep Frame 0 non-blocking and invariant to warm-up timing: let
            // ready base pipelines (shapes, glyphs, blits) draw at full speed
            // while holding effect and shader pipelines until the full required
            // scene set swaps in atomically.
            let effect_slots = self.effect_renderer.effect_pipeline_slots();
            self.pipelines.hold_effects_for_first_screen(effect_slots);
        }
        // The first screen can find every shape pipeline built. A later screen
        // with a shape of its own then draws that shape as triangles.
        self.pipelines
            .queue_mesh_on_lane(PassDepth::Off, MeshBlend::Paint, CompileLane::WarmUp);
    }

    /// Queues the shader warm-ups requested since the last call, each at the
    /// target it draws to (`cranpose_ui_graphics::request_shader_warm_ups`).
    pub(super) fn warm_requested_shaders(&mut self) {
        let requested = cranpose_ui_graphics::shader_warm_ups_after(self.shader_warm_ups_queued);
        if requested.is_empty() {
            return;
        }
        self.shader_warm_ups_queued += requested.len();
        self.effect_renderer.warm_shaders(&requested);
    }

    pub(super) fn warm_recent(&mut self, records: &crate::pipeline_records::PipelineRecords) {
        self.warm_fixed_pipelines(records, FixedWarmUp::AllRecorded);
        let shapes = &mut self.pipelines.shape_pipelines;
        let compiler = self.effect_renderer.compiler();
        for key in recorded_shape_keys(records) {
            shapes.warm_with(key, compiler);
        }
        self.effect_renderer.warm_recorded_shaders(records);
    }

    #[inline(never)]
    fn warm_fixed_pipelines(
        &self,
        records: &crate::pipeline_records::PipelineRecords,
        mode: FixedWarmUp,
    ) {
        let compiler = self.effect_renderer.compiler();
        self.for_each_fixed_pipeline(&mut |depth, pipeline, job| {
            #[cfg(not(target_arch = "wasm32"))]
            if let FixedWarmUp::FirstScreenDepth(wanted) = mode
                && depth != wanted
            {
                return;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = depth;
            if let Some(fixed) = records.fixed.iter().find(|f| f.entry == pipeline.label())
                && (mode == FixedWarmUp::AllRecorded || fixed.first_screen)
            {
                let backend = self.pipelines.adapter_backend;
                pipeline.queue(compiler, CompileLane::WarmUp, backend, job);
            }
        });
    }

    // Hands `visit` every fixed pipeline, the effect renderer's too, with its
    // pass depth and the job that builds it. Base overlay pipelines (glyphs,
    // images, shadows, scene) come before effect pipelines so Frame 0 gets them
    // ahead of held blur/glass pipelines.
    #[inline(never)]
    pub(super) fn for_each_fixed_pipeline(
        &self,
        visit: &mut dyn FnMut(PassDepth, &FixedPipeline, FixedPipelineJobFactory<'_>),
    ) {
        for depth in PassDepth::BOTH {
            for quads in [GlyphQuads::Plain, GlyphQuads::Aligned, GlyphQuads::Turned] {
                visit(
                    depth,
                    self.pipelines.glyph_atlas_pipeline_resource(depth, quads),
                    &|| self.pipelines.glyph_atlas_pipeline_job(depth, quads),
                );
            }
            for (alpha_mask, rounded) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let variant = ImageVariant {
                    depth,
                    alpha_mask,
                    rounded,
                };
                for blend_mode in [BlendMode::SrcOver, BlendMode::Src, BlendMode::DstOut] {
                    visit(
                        depth,
                        self.pipelines.image_pipeline_resource(blend_mode, variant),
                        &|| self.pipelines.image_pipeline_job(blend_mode, variant),
                    );
                }
            }
            visit(
                depth,
                &self.pipelines.rrect_shadow_pipeline[depth.index()],
                &|| self.pipelines.rrect_shadow_pipeline_job(depth),
            );
        }
        visit(PassDepth::Off, self.output_converter.pipeline(), &|| {
            self.output_converter.job()
        });
        self.for_each_scene_pipeline(visit);
        self.effect_renderer.for_each_fixed(&self.device, visit);
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "startup and lazy stand-in warm-up methods live in their own module"
)]
impl RendererPipelines {
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn live_epoch_for(&self, kept: bool) -> u64 {
        if kept {
            self.compiler.live_epoch()
        } else {
            self.stand_ins.last_live_epoch()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn needs_background_start(&self) -> bool {
        self.compiler.has_start_pending()
            || (self.device_cache.has_watcher()
                && !self.compiler.has_live_worker()
                && crate::pipeline_persist::has_dirty_dormant())
    }

    #[inline]
    pub(crate) fn glyph_lane(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
        default: CompileLane,
    ) -> CompileLane {
        #[cfg(not(target_arch = "wasm32"))]
        if depth == PassDepth::Off && matches!(quads, GlyphQuads::Aligned | GlyphQuads::Plain) {
            return CompileLane::StandIn;
        }
        #[cfg(target_arch = "wasm32")]
        let _: (PassDepth, GlyphQuads) = (depth, quads);
        default
    }

    pub(crate) fn built_glyph_atlas_pipeline(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> Option<&wgpu::RenderPipeline> {
        self.glyph_atlas_pipeline_resource(depth, quads)
            .built_if_unheld(&self.compiler)
            .or_else(|| {
                (quads == GlyphQuads::Aligned).then_some(())?;
                self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Plain)
                    .built_if_unheld(&self.compiler)
            })
    }

    pub(crate) fn glyph_atlas_pipeline_ready_now(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
    ) -> bool {
        let resource = self.glyph_atlas_pipeline_resource(depth, quads);
        if resource.is_ready_now(&self.compiler, self.adapter_backend) {
            return true;
        }
        if quads != GlyphQuads::Aligned {
            return false;
        }
        let plain = self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Plain);
        !self.compiler.holds_pipeline(plain.slot_addr()) && plain.built().is_some()
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn retained_glyph_quads(
        &self,
        depth: PassDepth,
        viewport: super::ViewportUniformParams,
        origin: [f32; 2],
    ) -> Option<GlyphQuads> {
        let aligned = viewport.transform.is_identity()
            && super::glyph_rect_aligned([origin[0], origin[1], 0.0, 0.0], viewport.offset);
        let quads = if aligned {
            GlyphQuads::Aligned
        } else {
            GlyphQuads::Plain
        };
        (!self.has_instant_stand_in(depth, InstantBlend::SrcOver)
            || self.glyph_atlas_pipeline_ready_now(depth, quads))
        .then_some(quads)
    }

    fn glyph_quads_ready(&self, depth: PassDepth, quads: GlyphQuads) -> bool {
        let lane = self.glyph_lane(depth, quads, CompileLane::Demanded);
        self.glyph_atlas_pipeline_resource(depth, quads)
            .ready_or_queue_on_lane(&self.compiler, lane, self.adapter_backend, || {
                self.glyph_atlas_pipeline_job(depth, quads)
            })
    }

    // Lays shared plain and turned glyphs as instant triangles when the
    // source-over stand-in is built and a referenced glyph pipeline compiles.
    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(crate) fn awaits_solid_fill_stand_in(
        &self,
        depth: PassDepth,
        key: super::ShapePipelineKey,
    ) -> bool {
        self.draws_triangles(depth)
            && self
                .shape_pipelines
                .get(key, crate::run_store::PathLayout::Records)
                .is_none()
    }

    pub(crate) fn lay_glyphs(
        &self,
        depth: PassDepth,
        (glyphs, cmds): (&GlyphInstances, &[GlyphDrawCmd]),
        instant: &mut InstantTriangles,
    ) {
        if !self.has_instant_stand_in(depth, InstantBlend::SrcOver) {
            return;
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
        let has_plain = glyphs.has_plain();
        #[cfg(any(target_arch = "wasm32", target_os = "zkvm"))]
        let has_plain = !glyphs.plain.is_empty();
        if has_plain
            && self
                .built_glyph_atlas_pipeline(depth, GlyphQuads::Plain)
                .is_none()
        {
            let drawn = cmds
                .iter()
                .fold(GlyphQuadsSet::default(), |set, cmd| set.with(cmd.quads()));
            let stood_in = [GlyphQuads::Plain, GlyphQuads::Aligned]
                .into_iter()
                .filter(|&quads| drawn.contains(quads) && !self.glyph_quads_ready(depth, quads))
                .fold(GlyphQuadsSet::default(), GlyphQuadsSet::with);
            if !stood_in.is_empty() {
                #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
                instant.lay_glyphs(
                    (GlyphKind::Plain, stood_in),
                    glyphs
                        .plain
                        .iter()
                        .chain(glyphs.plain_chunks_iter())
                        .map(|glyph| glyph.quad().instant_corners()),
                );
                #[cfg(any(target_arch = "wasm32", target_os = "zkvm"))]
                instant.lay_glyphs(
                    (GlyphKind::Plain, stood_in),
                    glyphs
                        .plain
                        .iter()
                        .map(|glyph| glyph.quad().instant_corners()),
                );
            }
        }
        if !glyphs.turned.is_empty() && !self.glyph_quads_ready(depth, GlyphQuads::Turned) {
            let stood_in = GlyphQuadsSet::default().with(GlyphQuads::Turned);
            instant.lay_glyphs(
                (GlyphKind::Turned, stood_in),
                glyphs.turned.iter().map(TurnedGlyph::instant_corners),
            );
        }
    }

    // Returns `stand_in` when the matching instant pipeline is ready for
    // `depth`, or queues it lazily when a composite misses.
    #[inline]
    pub(crate) fn take_composite_stand_in(
        &self,
        depth: PassDepth,
        stand_in: Option<LayerStandIn>,
    ) -> Option<LayerStandIn> {
        let (blend, waiting) = stand_in?;
        if self.has_instant_stand_in(depth, blend) {
            return Some((blend, waiting));
        }
        self.queue_instant_stand_in(depth, blend);
        None
    }

    fn supports_stand_in_queue(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            true
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.adapter_backend == wgpu::Backend::BrowserWebGpu
                && self.compiler.is_compiling_in_background()
        }
    }

    #[cold]
    fn queue_stand_in(
        &self,
        pipeline: &FixedPipeline,
        lane: CompileLane,
        job: FixedPipelineJobFactory<'_>,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        pipeline.queue(&self.compiler, lane, self.adapter_backend, job);
        #[cfg(target_arch = "wasm32")]
        pipeline.queue_or_start_background(&self.compiler, (lane, self.adapter_backend), job);
    }

    pub(super) fn mesh_pipeline_job(
        &self,
        depth: PassDepth,
        blend: MeshBlend,
    ) -> crate::fixed_pipeline::FixedPipelineJob {
        crate::mesh_fallback::mesh_pipeline_job(
            &self.device,
            self.pipeline_cache.clone(),
            self.composition_format,
            (depth, blend),
        )
    }

    // Whether a pass with a depth buffer needs the triangles of `blend`: a
    // screen without a shape that erases builds no pipeline for it.
    pub(super) fn blends_triangles(&self, blend: MeshBlend) -> bool {
        blend == MeshBlend::Paint
            || self
                .mesh_resource(PassDepth::Off, blend)
                .is_queued_or_built()
    }

    // The rare triangles that erase hold no other build up.
    #[cold]
    pub(crate) fn queue_mesh_stand_in(&self, depth: PassDepth, blend: MeshBlend) {
        let lane = match blend {
            MeshBlend::Paint => stand_in_lane(depth),
            MeshBlend::Erase => CompileLane::Demanded,
        };
        self.queue_mesh_on_lane(depth, blend, lane);
    }

    #[cold]
    fn queue_mesh_on_lane(&self, depth: PassDepth, blend: MeshBlend, lane: CompileLane) {
        if !self.supports_stand_in_queue() {
            return;
        }
        self.queue_stand_in(self.mesh_resource(depth, blend), lane, &|| {
            self.mesh_pipeline_job(depth, blend)
        });
    }

    #[cold]
    pub(crate) fn queue_instant_stand_in(&self, depth: PassDepth, blend: InstantBlend) {
        self.queue_instant_on_lane(depth, blend, stand_in_lane(depth));
    }

    #[cold]
    pub(super) fn queue_instant_on_lane(
        &self,
        depth: PassDepth,
        blend: InstantBlend,
        lane: CompileLane,
    ) {
        let Some(instant) = self
            .instant
            .as_ref()
            .filter(|_| self.supports_stand_in_queue())
        else {
            return;
        };
        let pipeline = instant.pipeline(depth, blend);
        let job = || {
            instant.job(
                &self.device,
                self.pipeline_cache.clone(),
                self.composition_format,
                (depth, blend),
            )
        };
        #[cfg(not(target_arch = "wasm32"))]
        pipeline.queue(&self.compiler, lane, self.adapter_backend, &job);
        #[cfg(target_arch = "wasm32")]
        pipeline.queue_or_start_background(&self.compiler, (lane, self.adapter_backend), &job);
    }

    // Queues the instant tier, what draws take while their own pipelines
    // compile. Launches without a driver pipeline cache (`Cold` or `Compiled`)
    // put the source-over stand-in on `CompileLane::StandIn` so Frame 0 draws
    // with it immediately; `Cached` launches queue it on `CompileLane::WarmUp`
    // behind their cached first-screen loads.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn warm_instant_tier(
        &self,
        records: &crate::pipeline_records::PipelineRecords,
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) {
        let unrecorded = records.is_empty();
        let recorded_cold = records.has_first_screen()
            && first_screen == crate::pipeline_disk_cache::FirstScreenPipelines::Cold;
        let first_screen_drew = |drew: &dyn Fn(&str) -> bool| {
            recorded_cold
                && records
                    .fixed
                    .iter()
                    .any(|fixed| fixed.first_screen && drew(&fixed.entry))
        };
        let first_screen_draws_shapes = records.shapes.iter().any(|shape| shape.first_screen);
        if !records.has_first_screen() || (recorded_cold && first_screen_draws_shapes) {
            self.queue_mesh_stand_in(PassDepth::Off, MeshBlend::Paint);
        }
        if !records.has_first_screen() || !first_screen.uses_driver_cache() {
            self.queue_instant_stand_in(PassDepth::Off, InstantBlend::SrcOver);
        }
        if recorded_cold {
            self.queue_first_screen_blends(records);
        }
        for quads in [GlyphQuads::Aligned, GlyphQuads::Plain] {
            let resource = self.glyph_atlas_pipeline_resource(PassDepth::Off, quads);
            let unrecorded_aligned = unrecorded && quads == GlyphQuads::Aligned;
            if unrecorded_aligned || first_screen_drew(&|entry| entry == resource.label()) {
                self.warm_glyphs(quads);
            }
        }
    }

    // Queues what images and shapes of the rarer blend modes take, where the
    // recorded first screen drew them.
    #[cfg(not(target_arch = "wasm32"))]
    fn queue_first_screen_blends(&self, records: &crate::pipeline_records::PipelineRecords) {
        for blend in [InstantBlend::Src, InstantBlend::DstOut] {
            if records
                .fixed
                .iter()
                .any(|fixed| fixed.first_screen && blend.matches_first_screen(&fixed.entry))
            {
                self.queue_instant_stand_in(PassDepth::Off, blend);
            }
        }
        if first_screen_shape_pipeline_keys(records)
            .any(|key| MeshBlend::of(key.blend_mode) == MeshBlend::Erase)
        {
            self.queue_mesh_stand_in(PassDepth::Off, MeshBlend::Erase);
        }
    }

    // Behind the stand-ins: a Mali driver compiles one pipeline at a time. The
    // instant pipeline draws glyphs too, so the glyphs' own one would only hold
    // up the first frame's other draws.
    #[cfg(not(target_arch = "wasm32"))]
    fn warm_glyphs(&self, quads: GlyphQuads) {
        self.queue_stand_in(
            self.glyph_atlas_pipeline_resource(PassDepth::Off, quads),
            CompileLane::WarmUp,
            &|| self.glyph_atlas_pipeline_job(PassDepth::Off, quads),
        );
    }
}

fn stand_in_lane(depth: PassDepth) -> CompileLane {
    match depth {
        PassDepth::Off => CompileLane::StandIn,
        PassDepth::On => CompileLane::Demanded,
    }
}

pub(super) fn warm_trig_if_recorded(
    fill: &crate::arc_trig_fill::ArcTrigFill,
    first_screen: &[u64],
) {
    if first_screen.contains(&crate::arc_trig_fill::FIRST_SCREEN_KEY) {
        fill.warm();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn first_screen_shape_pipeline_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> + '_ {
    records
        .shapes
        .iter()
        .filter(|shape| shape.first_screen)
        .map(|shape| shape.entry)
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::PackedShapeKey::unpack)
}

// Shape keys eligible for recorded pipeline warm-up.
pub(super) fn recorded_shape_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> + '_ {
    records
        .shapes
        .iter()
        .map(|shape| shape.entry)
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::PackedShapeKey::unpack)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_device_cache(
    device: &std::sync::Arc<wgpu::Device>,
) -> (
    std::sync::Arc<crate::device_pipeline_cache::DevicePipelineCache>,
    Option<wgpu::PipelineCache>,
    std::sync::Arc<crate::pipeline_records::PipelineRecords>,
    crate::pipeline_recorder::PipelineRecorder,
    Vec<u64>,
) {
    let device_cache = crate::device_pipeline_cache::DevicePipelineCache::of(device);
    let records = std::sync::Arc::clone(&device_cache.records);
    let first_screen = first_screen_shape_keys(&records);
    let pipeline_cache = device_cache.cache.clone();
    let recorder = device_cache.recorder.clone();
    (
        device_cache,
        pipeline_cache,
        records,
        recorder,
        first_screen,
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn first_screen_shape_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> Vec<u64> {
    records
        .shapes
        .iter()
        .filter(|shape| shape.first_screen)
        .map(|shape| shape.entry)
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[expect(
    clippy::multiple_inherent_impl,
    reason = "off-frame launcher lives beside warm-up logic"
)]
impl GpuRenderer {
    // A launch whose records hold no first screen. With no record at all the
    // first screen is unknown, which is not an empty one: beside the instant
    // tier (`warm_instant_tier`), the flat solid rect fill every screen draws
    // builds while it composes, and its first frame queues what its scene
    // draws with (`scene_families`).
    pub(super) fn warm_unrecorded_first_screen(
        &mut self,
        records: &crate::pipeline_records::PipelineRecords,
    ) {
        if records.is_empty() {
            let compiler = self.effect_renderer.compiler();
            self.pipelines
                .shape_pipelines
                .warm_with(crate::render::ShapePipelineKey::SOLID_RECT, compiler);
        }
    }

    pub(super) fn finish_init(
        &mut self,
        records: &crate::pipeline_records::PipelineRecords,
        first_screen_pipelines: crate::pipeline_disk_cache::FirstScreenPipelines,
        setup_guard: crate::pipeline_compiler::FrameGuard,
        workers: crate::gpu_target::StartupWorkers,
    ) {
        self.pipelines
            .recorder
            .note_previous_records(!records.is_empty());
        self.queue_output_conversion();
        self.warm_first_screen(records, first_screen_pipelines);
        self.warm_requested_shaders();
        drop(setup_guard);
        let start_now = match workers {
            crate::gpu_target::StartupWorkers::StartNow => true,
            crate::gpu_target::StartupWorkers::AfterPlaceholder
            | crate::gpu_target::StartupWorkers::Defer => false,
        };
        if start_now {
            let started = self.pipelines.compiler.start_pending_off_frame();
            #[cfg(not(target_arch = "wasm32"))]
            if !started && first_screen_pipelines.uses_driver_cache() {
                crate::pipeline_compiler::clear_parsed_shaders_if_all_idle();
            }
            #[cfg(target_arch = "wasm32")]
            let _ = started;
        }
    }

    pub(crate) fn start_pending_background_work(&self) {
        let worker_alive = self.pipelines.compiler.start_pending_off_frame();
        if !worker_alive
            && self.pipelines.device_cache.has_watcher()
            && crate::pipeline_persist::has_dirty_dormant()
        {
            crate::pipeline_persist::activate_dormant_off_frame();
        }
    }
}
