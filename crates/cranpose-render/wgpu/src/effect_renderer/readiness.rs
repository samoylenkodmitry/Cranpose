// Pipeline readiness for effects, blurs and substrates: the checks reporting
// the exact compiling pipelines a stand-in waited on, and the composites a
// launch with no record builds as its first frame starts.

use cranpose_ui_graphics::{BlendMode, RenderEffect, SubstrateSpec, TileMode};

use super::{
    BLUR_TILE_MODES, CaptureSubstrates, CompositeSampleMode, CompositeVariant, EffectRenderer,
    RoundedCompositeMask,
    blur_draw::blur_block,
    blur_pipelines::BlurPipeline,
    blur_scratch_size,
    composite::{CompositeMask, unmasked_nearest},
};
use crate::{
    pending_pipelines::{PendingKind, PendingPipeline},
    pipeline_compiler::CompileLane,
    render::PassDepth,
};

// The programs with which an effect draws its shaders.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShaderPrograms {
    Own,
    // Its own too. Until they are built, the effect's node has a last look to
    // draw.
    OwnAfterLastLook,
    // The ones that the effect's node drew last, which are ready.
    OfLastLook,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "effect readiness checks in their file"
)]
impl EffectRenderer {
    // Queues on the warm-up lane the source-over `composite` a launch's
    // first scene draws a layer with, without a depth buffer.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warm_composite(
        &self,
        device: &wgpu::Device,
        composite: crate::render::scene_families::LayerComposite,
    ) {
        use super::ProjectiveVariant;
        use crate::render::scene_families::LayerComposite;

        let (lane, depth) = (CompileLane::WarmUp, PassDepth::Off);
        drop(match composite {
            LayerComposite::GridBlit { masked } => {
                let mask = CompositeMask::rounded(masked);
                let sampling =
                    unmasked_nearest(self.adapter_backend, CompositeSampleMode::Nearest, mask);
                let variant = CompositeVariant::new(sampling, depth);
                self.prefetch_blit(lane, device, BlendMode::SrcOver, variant)
            }
            LayerComposite::FlatProjective { masked } => {
                let texels = ProjectiveVariant {
                    composite: CompositeVariant::new(true, depth),
                    mask: CompositeMask::rounded(masked),
                };
                self.prefetch_projective(lane, device, BlendMode::SrcOver, texels)
            }
        });
    }

    // Whether `effect` draws without waiting for a pipeline to compile,
    // recording every compiling pipeline it misses into `missing`.
    pub(crate) fn effect_ready_or_pending(
        &mut self,
        device: &wgpu::Device,
        (effect, programs): (&RenderEffect, ShaderPrograms),
        source_size: (u32, u32),
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        match effect {
            RenderEffect::Shader { shader } => {
                let lane = match programs {
                    ShaderPrograms::Own => Some(CompileLane::Demanded),
                    ShaderPrograms::OwnAfterLastLook => Some(CompileLane::Covered),
                    ShaderPrograms::OfLastLook => None,
                };
                let missing_program =
                    lane.and_then(|lane| self.shader_cache.missing_to_draw(shader, lane));
                let mut ready = match missing_program {
                    Some(pending) => {
                        missing(pending);
                        false
                    }
                    None => true,
                };
                for (spec, sizes) in
                    CaptureSubstrates::new(shader.substrates(), None, source_size).iter()
                {
                    ready &=
                        self.substrate_ready(device, spec, source_size, sizes.scratch, missing);
                }
                ready
            }
            RenderEffect::Blur {
                radius_x,
                radius_y,
                edge_treatment,
            } => self.blur_draws_now(
                device,
                *edge_treatment,
                source_size,
                (*radius_x, *radius_y),
                missing,
            ),
            RenderEffect::Offset { .. } => {
                let ready = self.offset_pipeline.ready_or_queue(
                    &self.compiler,
                    self.adapter_backend,
                    || self.offset_pipeline_job(device),
                );
                if !ready {
                    missing(PendingPipeline::fixed(
                        &self.offset_pipeline,
                        PendingKind::Other,
                    ));
                }
                ready
            }
            RenderEffect::Chain { first, second } => {
                let first =
                    self.effect_ready_or_pending(device, (first, programs), source_size, missing);
                let second =
                    self.effect_ready_or_pending(device, (second, programs), source_size, missing);
                first & second
            }
        }
    }

    // Whether a blur by `radius_x` and `radius_y` of a `source_size` source
    // draws now, recording every compiling pipeline it misses into `missing`.
    pub(crate) fn blur_draws_now(
        &self,
        device: &wgpu::Device,
        edge_treatment: TileMode,
        source_size: (u32, u32),
        (radius_x, radius_y): (f32, f32),
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        if radius_x <= 0.0 && radius_y <= 0.0 {
            return true;
        }
        let tile_mode = BLUR_TILE_MODES
            .iter()
            .position(|mode| *mode == edge_treatment)
            .unwrap_or(0);
        let (width, height) = source_size;
        let scratch = blur_scratch_size(radius_x, radius_y, width, height);
        self.blur_pipelines_ready(device, tile_mode, source_size, scratch, missing)
    }

    // Queues the source-over blit that draws the finished result of an effect
    // this frame leaves out, and records it into `missing` while it compiles:
    // the frame that draws the effect then has the blit too.
    pub(crate) fn await_result_blit(
        &self,
        device: &wgpu::Device,
        sample_mode: CompositeSampleMode,
        rounded_mask: Option<RoundedCompositeMask>,
        missing: &mut impl FnMut(PendingPipeline),
    ) {
        let mask = CompositeMask::rounded(rounded_mask.is_some());
        let sampling = unmasked_nearest(self.adapter_backend, sample_mode, mask);
        let variant = CompositeVariant::new(sampling, PassDepth::Off);
        let (blit, _, _) = self.blit_pipeline_target(BlendMode::SrcOver, variant);
        if !blit.ready_or_queue(&self.compiler, self.adapter_backend, || {
            self.blit_pipeline_job(device, BlendMode::SrcOver, variant)
        }) {
            missing(PendingPipeline::fixed(blit, PendingKind::Other));
        }
    }

    fn blur_pipeline_ready(
        &self,
        device: &wgpu::Device,
        pipeline: BlurPipeline,
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        if self.blurs.ready(device, pipeline) {
            return true;
        }
        missing(PendingPipeline::fixed(
            self.blurs.resource(pipeline),
            PendingKind::Other,
        ));
        false
    }

    fn substrate_ready(
        &self,
        device: &wgpu::Device,
        spec: SubstrateSpec,
        source_size: (u32, u32),
        scratch: (u32, u32),
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        let clamp = 0;
        match spec {
            SubstrateSpec::Mean => self.blur_pipeline_ready(device, BlurPipeline::Mean, missing),
            SubstrateSpec::Average { block } => {
                block <= 1
                    || self.blur_pipeline_ready(
                        device,
                        BlurPipeline::Downsample {
                            block,
                            tile_mode: clamp,
                        },
                        missing,
                    )
            }
            SubstrateSpec::Blur { .. } => {
                self.blur_pipelines_ready(device, clamp, source_size, scratch, missing)
            }
            SubstrateSpec::WideBlur { .. } => {
                let kernel = BlurPipeline::Kernel { tile_mode: clamp };
                self.blur_pipeline_ready(device, kernel, missing)
            }
        }
    }

    fn blur_pipelines_ready(
        &self,
        device: &wgpu::Device,
        tile_mode: usize,
        (width, height): (u32, u32),
        (scratch_width, scratch_height): (u32, u32),
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        let block = blur_block((0, 0, width, height), (0, 0, scratch_width, scratch_height));
        let kernel = self.blur_pipeline_ready(device, BlurPipeline::Kernel { tile_mode }, missing);
        let downsample = block <= 1
            || self.blur_pipeline_ready(
                device,
                BlurPipeline::Downsample { block, tile_mode },
                missing,
            );
        kernel & downsample
    }

    pub(crate) fn clear_skipped_pending(&self) {
        self.skipped.pending.borrow_mut().clear();
    }

    pub(crate) fn skipped_pending_len(&self) -> usize {
        self.skipped.pending.borrow().len()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn extend_all_skipped_pending(&self, out: &mut Vec<PendingPipeline>) {
        out.extend(self.skipped.pending.borrow().iter().cloned());
    }
}
