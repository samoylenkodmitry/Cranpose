use cranpose_ui_graphics::RuntimeShader;

use super::{EffectRenderer, ReservedShaderUniforms};
use crate::{offscreen::OffscreenTarget, render::TargetRect};

// What each band of one painting draws with. A painting outlives the frame
// that asked for it, and so do its uniforms.
pub(crate) struct PaintingDraw {
    pipeline: wgpu::RenderPipeline,
    source: wgpu::BindGroup,
    uniforms: wgpu::BindGroup,
}

impl PaintingDraw {
    pub(crate) fn draw_band(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        (x, y, width, height): TargetRect,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.source, &[]);
        pass.set_bind_group(1, &self.uniforms, &[0]);
        pass.set_scissor_rect(x, y, width, height);
        pass.draw(0..4, 0..1);
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the draw of a painting in its file"
)]
impl EffectRenderer {
    // The draw of `shader` over `source` for a painting, or `None` while its
    // pipeline compiles.
    pub(crate) fn painting_draw(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        (source, layer_pixel_rect): (&OffscreenTarget, [f32; 4]),
        shader: &RuntimeShader,
    ) -> Option<PaintingDraw> {
        let (pipeline, _) = self.shader_cache.get_or_create(shader)?;
        let pipeline = pipeline.clone();
        let mut padded = [0.0f32; RuntimeShader::MAX_UNIFORMS];
        ReservedShaderUniforms::of_layer(layer_pixel_rect, source.input_size())
            .write_padded(shader, &mut padded);
        let contents: &[u8] = bytemuck::cast_slice(&padded);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Painting Uniforms"),
            size: contents.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniforms, 0, contents);
        let uniforms = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Painting Uniforms"),
            layout: &self.effect_uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniforms,
                    offset: 0,
                    size: wgpu::BufferSize::new(contents.len() as u64),
                }),
            }],
        });
        let source = source.get_or_create_bind_group(
            device,
            &self.effect_texture_bind_group_layout,
            &self.effect_linear_sampler,
        );
        Some(PaintingDraw {
            pipeline,
            source: source.clone(),
            uniforms,
        })
    }
}
