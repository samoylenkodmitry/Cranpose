// Batched runtime shader draws: prepared into a parent pass, or encoded
// together into one shared atlas pass for isolated foreground layers and
// their cache fills.

use cranpose_ui_graphics::RuntimeShader;

use super::{
    EffectRenderer, QuadPlacement, RoundedCompositeMask, SubstrateRegions,
    glass_interior::{MIN_INTERIOR_PIXELS, frame_strips_around},
    reserved_uniforms::ReservedShaderUniforms,
    shaded_pixels,
    upload_specs::effect_uniform_spec,
};
use crate::{
    draw_cost::DrawSplit,
    draw_pass::TrackedPass,
    frame_graph::{FrameCommandRecorder, UniformUpload, UploadAllocatorId},
    gpu_target::AtlasViewportBounds,
    offscreen::OffscreenTarget,
    render::TargetRect,
    scissor::intersect_target_rects,
    shader_cache::ShaderPipelineFit,
};

// Runtime shader drawn into a pass over `dest_viewport`, placed in the pass
// target by `placement`, sampling `source_region` of `source` (standing for
// `source_logical_size` pixels when downscaled), clipped by `rounded_mask` in
// region pixels and scaled by `alpha`.
#[derive(Clone, Copy)]
pub(crate) struct ShaderCompositeBatchItem<'a> {
    pub(crate) source: &'a OffscreenTarget,
    pub(crate) shader: &'a RuntimeShader,
    pub(crate) layer_pixel_rect: [f32; 4],
    pub(crate) source_region: Option<(f32, f32, f32, f32)>,
    pub(crate) source_logical_size: Option<(f32, f32)>,
    pub(crate) substrate_regions: SubstrateRegions,
    pub(crate) rounded_mask: Option<RoundedCompositeMask>,
    pub(crate) alpha: f32,
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) dest_viewport: (f32, f32, f32, f32),
    pub(crate) placement: QuadPlacement,
}

fn atlas_texture<'a>(item: &ShaderCompositeBatchItem<'a>) -> &'a wgpu::BindGroup {
    let texture = item.source.cached_bind_group();
    texture.expect("shader atlas texture bind group prepared above")
}

pub(crate) struct PreparedShaderDraw {
    uniform: UniformUpload,
    scissor: Option<(u32, u32, u32, u32)>,
    dest_viewport: (f32, f32, f32, f32),
    viewport: (f32, f32, f32, f32),
    pipeline: wgpu::RenderPipeline,
    interior: Option<(wgpu::RenderPipeline, TargetRect)>,
    pub(crate) split: Option<Box<DrawSplit>>,
}

impl PreparedShaderDraw {
    // The part of a target of `size` that the draw may touch.
    pub(super) fn scissor_in(&self, size: (u32, u32)) -> TargetRect {
        self.scissor.unwrap_or((0, 0, size.0, size.1))
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "shader atlas batching in its file"
)]
impl EffectRenderer {
    pub(crate) fn prepare_shader_draw<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        device: &wgpu::Device,
        item: &ShaderCompositeBatchItem<'_>,
    ) -> Option<PreparedShaderDraw> {
        let (pipeline, fit) = self.shader_cache.get_or_create(item.shader)?;
        let pipeline = pipeline.clone();
        self.record_shader_pipeline_fit(fit);
        let (dest_x, dest_y, _, _) = item.dest_viewport;
        let mask = item.rounded_mask.map(|mask| RoundedCompositeMask {
            rect: [
                mask.rect[0] - dest_x,
                mask.rect[1] - dest_y,
                mask.rect[2],
                mask.rect[3],
            ],
            radii: mask.radii,
        });
        let mut padded = [0.0f32; RuntimeShader::MAX_UNIFORMS];
        ReservedShaderUniforms {
            placement: item.placement.uniform,
            layer_pixel_rect: item.layer_pixel_rect,
            source_region: item.source_region,
            substrate_regions: item.substrate_regions,
            mask,
            logical_size: item.source_logical_size,
            alpha: item.alpha,
            input_size: item.source.input_size(),
        }
        .write_padded(item.shader, &mut padded);
        let uniform = recorder.upload_uniform(
            UploadAllocatorId::EffectUniform,
            effect_uniform_spec(),
            device,
            &self.effect_uniform_bind_group_layout,
            bytemuck::cast_slice(&padded),
        );

        let _: &wgpu::BindGroup = item.source.get_or_create_bind_group(
            device,
            &self.effect_texture_bind_group_layout,
            &self.effect_linear_sampler,
        );
        // The interior program draws the new look.
        let interior = if fit == ShaderPipelineFit::LastLook {
            None
        } else {
            self.glass_interior.prepare(
                device,
                item.shader,
                &padded,
                item.dest_viewport,
                item.scissor,
            )
        };
        Some(PreparedShaderDraw {
            uniform,
            scissor: item.scissor,
            dest_viewport: item.dest_viewport,
            viewport: item.placement.viewport,
            pipeline,
            interior,
            split: self
                .split_quad(item.shader, &item.placement, item.scissor)
                .map(Box::new),
        })
    }

    pub(super) fn draw_prepared_shader_rect(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        draw: &PreparedShaderDraw,
        texture: &wgpu::BindGroup,
        scissor: TargetRect,
    ) {
        pass.set_bind_group(0, texture, &[]);
        pass.set_bind_group(1, &draw.uniform.bind_group, &[draw.uniform.offset]);
        let (x, y, width, height) = draw.dest_viewport;
        let (left, top, view_width, view_height) = draw.viewport;
        pass.set_viewport_rect(left, top, view_width, view_height);
        self.debug_shader_pixels
            .set(self.debug_shader_pixels.get() + shaded_pixels((x, y, width, height), scissor));
        if let Some((ref interior_pipeline, inner_rect)) = draw.interior
            && let Some(inner) = intersect_target_rects(scissor, inner_rect)
            && u64::from(inner.2)
                .checked_mul(u64::from(inner.3))
                .is_some_and(|area| area >= MIN_INTERIOR_PIXELS)
        {
            let mut strips = frame_strips_around(scissor, inner).peekable();
            if strips.peek().is_some() {
                pass.set_pipeline(&draw.pipeline);
                for strip in strips {
                    pass.set_scissor_rect(strip.0, strip.1, strip.2, strip.3);
                    pass.draw(0..4, 0..1);
                }
            }
            pass.set_pipeline(interior_pipeline);
            pass.set_scissor_rect(inner.0, inner.1, inner.2, inner.3);
            pass.draw(0..4, 0..1);
            return;
        }
        pass.set_pipeline(&draw.pipeline);
        pass.set_scissor_rect(scissor.0, scissor.1, scissor.2, scissor.3);
        pass.draw(0..4, 0..1);
    }

    pub(crate) fn draw_prepared_shader_src_over(
        &mut self,
        pass: &mut TrackedPass<'_, '_>,
        viewport: (u32, u32),
        draw: &PreparedShaderDraw,
        texture: &wgpu::BindGroup,
    ) {
        let scissor = draw.scissor_in(viewport);
        self.draw_prepared_shader_rect(pass, draw, texture, scissor);
        pass.set_viewport(viewport);
    }

    pub(crate) fn encode_shader_atlas_pass<C>(
        &mut self,
        recorder: &mut C,
        device: &wgpu::Device,
        target: &OffscreenTarget,
        (label, mut load_op): (&'static str, wgpu::LoadOp<wgpu::Color>),
        [prepare_items, draw_items]: [&mut dyn Iterator<Item = ShaderCompositeBatchItem<'_>>; 2],
    ) -> Result<u32, String>
    where
        C: FrameCommandRecorder,
    {
        let mut prepared = std::mem::take(&mut self.shader_prepared_draws);
        prepared.clear();
        let result = (|| -> Result<u32, String> {
            for item in prepare_items {
                let draw = self
                    .prepare_shader_draw(recorder, device, &item)
                    .ok_or_else(|| "shader atlas draw failed to compile".to_string())?;
                if item.source.cached_bind_group().is_none() {
                    return Err("shader atlas draw missing cached texture bind group".to_string());
                }
                prepared.push(draw);
            }
            if prepared.is_empty() {
                return Ok(0);
            }
            let count = u32::try_from(prepared.len()).unwrap_or(u32::MAX);
            let viewport = (target.width, target.height);
            let bounds = AtlasViewportBounds::WithinTarget;
            let mut passes = 0;
            let splits = prepared.iter().any(|draw| draw.split.is_some());
            let mut rest = prepared.iter();
            loop {
                // Draws that stay whole share a pass, up to one that splits.
                let split = {
                    // The draws after a split one blend over the clear in
                    // other submits.
                    let fast_clear = &self.anv_fast_clear;
                    let atlas = target.view.texture();
                    let clear = splits.then(|| fast_clear.prepare_whole(device, atlas, load_op));
                    let mut raw_pass = recorder.begin_color_pass(label, &target.view, load_op);
                    if let Some(clear) = &clear {
                        fast_clear.draw_whole(&mut raw_pass, clear);
                    }
                    let mut pass = TrackedPass::new(&mut raw_pass, viewport, bounds);
                    loop {
                        let Some((draw, item)) = rest.next().zip(draw_items.next()) else {
                            break None;
                        };
                        let texture = atlas_texture(&item);
                        if draw.split.is_some() {
                            break Some((draw, texture));
                        }
                        let scissor = draw.scissor_in(viewport);
                        self.draw_prepared_shader_rect(&mut pass, draw, texture, scissor);
                    }
                };
                passes += 1;
                let Some((draw, texture)) = split else {
                    break;
                };
                load_op = wgpu::LoadOp::Load;
                let pass = ((label, &target.view, load_op), viewport, bounds);
                passes += self.encode_prepared_rows(recorder, device, pass, draw, texture);
                if rest.len() == 0 {
                    break;
                }
            }
            self.debug_effects
                .set(self.debug_effects.get().saturating_add(count));
            Ok(passes)
        })();
        prepared.clear();
        self.shader_prepared_draws = prepared;
        result
    }
}
