use crate::{
    draw_pass::TrackedPass,
    instant_triangles::{InstantBlend, InstantGlyphs, InstantTriangles, LayerStandIn},
    pipeline_compiler::CompileLane,
    render::{
        GlyphDrawCmd, GlyphInstance, GlyphInstances, GlyphKind, GlyphQuads, GpuRenderer, PassDepth,
        RendererPipelines, TurnedGlyph,
    },
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "glyph stand-in dispatch lives alongside glyph stand-in warm-up"
)]
impl GpuRenderer {
    pub(super) fn glyph_pipeline_or_stand_in<'a>(
        &'a self,
        pass: &mut TrackedPass<'_, '_>,
        (uniform_slot, depth, quads): (usize, PassDepth, GlyphQuads),
        stand_in: Option<(InstantGlyphs<'_>, std::ops::Range<u32>)>,
    ) -> Result<Option<&'a wgpu::RenderPipeline>, String> {
        let own = self.pipelines.built_glyph_atlas_pipeline(depth, quads);
        if own.is_none()
            && let Some((laid, instances)) = stand_in
        {
            self.viewport_uniforms.bind(pass, uniform_slot)?;
            laid.draw(pass, instances);
            self.pipelines
                .note_glyph_stand_in(&self.frame_stats, depth, quads);
            return Ok(None);
        }
        Ok(own.or_else(|| {
            self.pipelines
                .glyph_atlas_pipeline(&self.frame_stats, depth, quads)
        }))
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
            .built()
            .or_else(|| {
                (quads == GlyphQuads::Aligned).then_some(())?;
                self.glyph_atlas_pipeline_resource(depth, GlyphQuads::Plain)
                    .built()
            })
    }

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
            || self.built_glyph_atlas_pipeline(depth, quads).is_some())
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
    pub(crate) fn lay_glyphs(
        &self,
        depth: PassDepth,
        (glyphs, cmds): (&GlyphInstances, &[GlyphDrawCmd]),
        instant: &mut InstantTriangles,
    ) {
        if !self.has_instant_stand_in(depth, InstantBlend::SrcOver) {
            return;
        }
        if !glyphs.plain.is_empty()
            && self
                .built_glyph_atlas_pipeline(depth, GlyphQuads::Plain)
                .is_none()
        {
            let (mut has_plain, mut has_aligned) = (false, false);
            for cmd in cmds {
                match cmd.quads() {
                    GlyphQuads::Plain => has_plain = true,
                    GlyphQuads::Aligned => has_aligned = true,
                    GlyphQuads::Turned => {}
                }
            }
            let need_plain = has_plain && !self.glyph_quads_ready(depth, GlyphQuads::Plain);
            let need_aligned = has_aligned && !self.glyph_quads_ready(depth, GlyphQuads::Aligned);
            if need_plain || need_aligned {
                instant.lay_glyphs(
                    GlyphKind::Plain,
                    glyphs.plain.iter().map(GlyphInstance::instant_corners),
                );
            }
        }
        if !glyphs.turned.is_empty() && !self.glyph_quads_ready(depth, GlyphQuads::Turned) {
            instant.lay_glyphs(
                GlyphKind::Turned,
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
        #[cfg(not(target_arch = "wasm32"))]
        self.queue_instant_stand_in(depth, blend);
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    pub(super) fn queue_mesh_stand_in(&self, depth: PassDepth) {
        let lane = match depth {
            PassDepth::Off => CompileLane::StandIn,
            PassDepth::On => CompileLane::Demanded,
        };
        self.mesh_pipelines[depth.index()].queue(
            &self.compiler,
            lane,
            self.adapter_backend,
            crate::mesh_fallback::mesh_pipeline_job(
                &self.device,
                self.pipeline_cache.clone(),
                self.composition_format,
                depth,
            ),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    pub(crate) fn queue_instant_stand_in(&self, depth: PassDepth, blend: InstantBlend) {
        let lane = match depth {
            PassDepth::Off => CompileLane::StandIn,
            PassDepth::On => CompileLane::Demanded,
        };
        self.instant.pipeline(depth, blend).queue(
            &self.compiler,
            lane,
            self.adapter_backend,
            self.instant.job(
                &self.device,
                self.pipeline_cache.clone(),
                self.composition_format,
                (depth, blend),
            ),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    // Queues the stand-ins the recorded first screen draws with while its own
    // pipelines compile. With no record the first screen is unknown: it takes
    // the mesh, source-over and glyph atlas stand-ins every screen of shapes
    // and text draws with, so a cold first frame never goes without them.
    pub(super) fn warm_instant_tier_for_records(
        &self,
        records: &crate::pipeline_records::PipelineRecords,
    ) {
        let unknown = records.is_empty();
        if unknown || records.shapes.iter().any(|shape| shape.first_screen) {
            self.queue_mesh_stand_in(PassDepth::Off);
        }
        for blend in InstantBlend::ALL {
            if (unknown && blend == InstantBlend::SrcOver)
                || records
                    .fixed
                    .iter()
                    .any(|fixed| fixed.first_screen && blend.matches_first_screen(&fixed.entry))
            {
                self.queue_instant_stand_in(PassDepth::Off, blend);
            }
        }
        for quads in [GlyphQuads::Aligned, GlyphQuads::Plain] {
            let resource = self.glyph_atlas_pipeline_resource(PassDepth::Off, quads);
            if unknown
                || records
                    .fixed
                    .iter()
                    .any(|fixed| fixed.first_screen && fixed.entry == resource.label())
            {
                resource.queue(
                    &self.compiler,
                    CompileLane::StandIn,
                    self.adapter_backend,
                    self.glyph_atlas_pipeline_job(PassDepth::Off, quads),
                );
            }
        }
    }
}

pub(super) fn warm_trig_if_recorded(
    fill: &crate::arc_trig_fill::ArcTrigFill,
    first_screen: &[u64],
    compiler: &crate::pipeline_compiler::PipelineCompiler,
) {
    if first_screen.contains(&crate::arc_trig_fill::FIRST_SCREEN_KEY) {
        fill.warm(compiler);
    }
}

pub(super) fn shape_keys_from_first_screen(
    first_screen: Vec<u64>,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> {
    first_screen
        .into_iter()
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::ShapePipelineKey::from_bits)
}

// The shape pipelines this build's launches drew, which its driver cache
// holds when it loaded.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn recorded_shape_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> + '_ {
    records
        .shapes
        .iter()
        .map(|shape| shape.entry)
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::ShapePipelineKey::from_bits)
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
        self.warm_first_screen(records, first_screen_pipelines);
        self.warm_requested_shaders();
        drop(setup_guard);
        if matches!(workers, crate::gpu_target::StartupWorkers::StartNow) {
            let started = self.pipelines.compiler.start_pending_off_frame();
            #[cfg(not(target_arch = "wasm32"))]
            if !started
                && first_screen_pipelines
                    == crate::pipeline_disk_cache::FirstScreenPipelines::Cached
            {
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
