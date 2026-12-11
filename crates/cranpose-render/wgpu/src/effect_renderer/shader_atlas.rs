// Batched runtime shader draws: prepared into a parent pass, or encoded
// together into one shared atlas pass for isolated foreground layers and
// their cache fills.

use super::{
    EffectRenderer, PreparedShaderDraw, RoundedCompositeMask, ShaderCompositeBatchItem,
    layer_pixels, reserved_uniforms::ReservedShaderUniforms, shaded_pixels,
    upload_specs::effect_uniform_spec,
};
use crate::{
    draw_pass::TrackedPass,
    frame_graph::{FrameCommandRecorder, UploadAllocatorId},
    gpu_target::AtlasViewportBounds,
    offscreen::OffscreenTarget,
};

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
        let specialization = item
            .shader
            .draw_specialization(layer_pixels(item.layer_pixel_rect));
        let (pipeline, fit) = self
            .shader_cache
            .get_or_create(item.shader, specialization)?;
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
        let padded = ReservedShaderUniforms {
            placement: item.placement.uniform,
            layer_pixel_rect: item.layer_pixel_rect,
            source_region: item.source_region,
            substrate_regions: item.substrate_regions,
            mask,
            logical_size: item.source_logical_size,
            alpha: item.alpha,
            input_size: item.source.input_size(),
        }
        .padded(item.shader);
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
        Some(PreparedShaderDraw {
            uniform,
            scissor: item.scissor,
            dest_viewport: item.dest_viewport,
            viewport: item.placement.viewport,
            pipeline,
        })
    }

    fn draw_prepared_shader_rect(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        viewport: (u32, u32),
        draw: &PreparedShaderDraw,
        texture: &wgpu::BindGroup,
    ) {
        pass.set_bind_group(0, texture, &[]);
        pass.set_bind_group(1, &draw.uniform.bind_group, &[draw.uniform.offset]);
        let (x, y, width, height) = draw.dest_viewport;
        let (left, top, view_width, view_height) = draw.viewport;
        pass.set_viewport_rect(left, top, view_width, view_height);
        let scissor = draw.scissor.unwrap_or((0, 0, viewport.0, viewport.1));
        self.debug_shader_pixels
            .set(self.debug_shader_pixels.get() + shaded_pixels((x, y, width, height), scissor));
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
        self.draw_prepared_shader_rect(pass, viewport, draw, texture);
        pass.set_viewport(viewport);
    }

    pub(crate) fn encode_shader_atlas_pass<'a, C, I>(
        &mut self,
        recorder: &mut C,
        device: &wgpu::Device,
        target: &OffscreenTarget,
        label: &'static str,
        items: I,
    ) -> Result<u32, String>
    where
        C: FrameCommandRecorder,
        I: IntoIterator<Item = ShaderCompositeBatchItem<'a>>,
        I::IntoIter: Clone,
    {
        let iter = items.into_iter();
        let mut prepared = std::mem::take(&mut self.shader_prepared_draws);
        prepared.clear();
        let result = (|| -> Result<u32, String> {
            for item in iter.clone() {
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
            {
                let mut raw_pass = recorder.begin_color_pass(
                    label,
                    &target.view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                let mut pass =
                    TrackedPass::new(&mut raw_pass, viewport, AtlasViewportBounds::WithinTarget);
                for (draw, item) in prepared.drain(..).zip(iter) {
                    let texture = item
                        .source
                        .cached_bind_group()
                        .expect("shader atlas texture bind group prepared above");
                    self.draw_prepared_shader_rect(&mut pass, viewport, &draw, texture);
                }
            }
            self.debug_effects
                .set(self.debug_effects.get().saturating_add(count));
            Ok(1)
        })();
        prepared.clear();
        self.shader_prepared_draws = prepared;
        result
    }
}
