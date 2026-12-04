// Pipeline readiness checks for effects, blurs and substrates, reporting the
// exact compiling pipelines a stand-in waited on.

use cranpose_ui_graphics::{RenderEffect, SubstrateSpec, TileMode};

use super::{
    BLUR_TILE_MODES, EffectRenderer, blur_block, blur_pipelines::BlurPipeline, blur_scratch_size,
    substrate_scratch_size,
};
use crate::pending_pipelines::{PendingKind, PendingPipeline};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "effect readiness checks in their file"
)]
impl EffectRenderer {
    // Whether `effect` draws without waiting for a pipeline to compile,
    // recording every compiling pipeline it misses into `missing`.
    pub(crate) fn effect_ready_or_pending(
        &mut self,
        device: &wgpu::Device,
        effect: &RenderEffect,
        layer_pixels: u64,
        source_size: (u32, u32),
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        match effect {
            RenderEffect::Shader { shader } => {
                let specialization = shader.draw_specialization(layer_pixels);
                let mut ready = match self.shader_cache.missing_to_draw(shader, specialization) {
                    Some(pending) => {
                        missing(pending);
                        false
                    }
                    None => true,
                };
                for &substrate in shader.substrates() {
                    ready &= self.substrate_ready(device, substrate, source_size, missing);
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
                    crate::pipeline_compiler::CompileLane::Demanded,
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
                    self.effect_ready_or_pending(device, first, layer_pixels, source_size, missing);
                let second = self.effect_ready_or_pending(
                    device,
                    second,
                    layer_pixels,
                    source_size,
                    missing,
                );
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
            SubstrateSpec::Blur { radius_px } => {
                let (width, height) = source_size;
                let scratch = substrate_scratch_size(radius_px, width, height);
                self.blur_pipelines_ready(device, clamp, source_size, scratch, missing)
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

    pub(crate) fn extend_skipped_pending_since(
        &self,
        start: usize,
        out: &mut smallvec::SmallVec<[PendingPipeline; 2]>,
    ) {
        let pending = self.skipped.pending.borrow();
        if let Some(slice) = pending.get(start..) {
            out.extend(slice.iter().cloned());
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn note_skipped_required(&self, stand_ins: &crate::pending_pipelines::StandIns) {
        for dep in self.skipped.pending.borrow().iter() {
            stand_ins.note_required(dep.clone());
        }
    }
}
