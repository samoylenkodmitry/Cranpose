// Draws of an app's shader that take the GPU too long for one submit: rows
// of the quad, each in a pass and a submit of its own.

use cranpose_ui_graphics::{BlendMode, RuntimeShader};

use super::{
    CompositeSampleMode, CompositeVariant, EffectRenderer, PreparedShaderDraw, QuadPlacement,
    composite::{CompositeMask, unmasked_nearest},
};
use crate::{
    draw_cost::DrawSplit,
    draw_pass::TrackedPass,
    frame_graph::FrameCommandRecorder,
    gpu_target::AtlasViewportBounds,
    offscreen::OffscreenTarget,
    render::{PassDepth, TargetRect},
    scissor::{intersect_target_rects, scissor_in_target},
};

pub(crate) type QuadPass<'a> = (
    &'static str,
    &'a wgpu::TextureView,
    wgpu::LoadOp<wgpu::Color>,
);

// Records a pass for each part of `split` and ends a submit with it.
fn encode_rows<C: FrameCommandRecorder>(
    recorder: &mut C,
    device: &wgpu::Device,
    (label, view, mut load_op): QuadPass<'_>,
    split: &DrawSplit,
    mut draw: impl FnMut(&mut wgpu::RenderPass<'_>, TargetRect),
) {
    for rows in split.rows() {
        draw(&mut recorder.begin_color_pass(label, view, load_op), rows);
        recorder.cut(device, &split.clock);
        load_op = wgpu::LoadOp::Load;
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "draws in rows in their file")]
impl EffectRenderer {
    // How the draw of `shader` at `placement` within `scissor` splits.
    #[inline]
    pub(super) fn split_quad(
        &self,
        shader: &RuntimeShader,
        placement: &QuadPlacement,
        scissor: Option<TargetRect>,
    ) -> Option<DrawSplit> {
        let area = scissor_in_target(placement.viewport, (u32::MAX, u32::MAX), [0.0, 0.0])?;
        let area = scissor.map_or(Some(area), |scissor| intersect_target_rects(area, scissor))?;
        self.shader_cache.split(shader, area)
    }

    // Draws the quad of `shader` over `scissor` of the pass's target with
    // what `bind` sets.
    pub(super) fn encode_shader_quad<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        device: &wgpu::Device,
        pass: QuadPass<'_>,
        (shader, scissor): (&RuntimeShader, Option<TargetRect>),
        bind: impl Fn(&mut wgpu::RenderPass<'_>),
    ) {
        let (label, view, load_op) = pass;
        let area = scissor.unwrap_or_else(|| {
            let target = view.texture();
            (0, 0, target.width(), target.height())
        });
        let draw = |pass: &mut wgpu::RenderPass<'_>, scissor: Option<TargetRect>| {
            bind(pass);
            if let Some((x, y, width, height)) = scissor {
                pass.set_scissor_rect(x, y, width, height);
            }
            pass.draw(0..4, 0..1);
        };
        let Some(split) = self.shader_cache.split(shader, area) else {
            draw(
                &mut recorder.begin_color_pass(label, view, load_op),
                scissor,
            );
            return;
        };
        encode_rows(recorder, device, pass, &split, |pass, rows| {
            draw(pass, Some(rows));
        });
        // The caller counts one.
        recorder.record_passes(split.parts - 1);
    }

    // Draws `prepared` in the parts of its split into a pass of their own
    // each over `target`. Returns the passes encoded.
    #[cold]
    #[inline(never)]
    pub(super) fn encode_prepared_rows<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        device: &wgpu::Device,
        (target, pass): (&OffscreenTarget, QuadPass<'_>),
        (prepared, split): (&PreparedShaderDraw, &DrawSplit),
        texture: &wgpu::BindGroup,
    ) -> u32 {
        let viewport = (target.width, target.height);
        encode_rows(recorder, device, pass, split, |raw_pass, rows| {
            let mut pass = TrackedPass::new(raw_pass, viewport, AtlasViewportBounds::WithinTarget);
            self.draw_prepared_shader_rect(&mut pass, prepared, texture, rows);
        });
        split.parts
    }

    // Whether the blit that shows a shader drawn ahead is built. While it
    // compiles, the frame counts as one without the shader and comes again.
    pub(crate) fn shows_draws_ahead(&self, device: &wgpu::Device) -> bool {
        let nearest = unmasked_nearest(
            self.adapter_backend,
            CompositeSampleMode::Nearest,
            CompositeMask::None,
        );
        let variant = CompositeVariant::new(nearest, PassDepth::Off);
        self.blit_pipeline(device, BlendMode::SrcOver, variant)
            .is_some()
    }

    // Draws `prepared` in the parts of its split into a cleared `target`, as
    // large as the target for which the draw was prepared.
    pub(crate) fn draw_ahead<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        device: &wgpu::Device,
        target: &OffscreenTarget,
        (prepared, split): (&PreparedShaderDraw, &DrawSplit),
        texture: &wgpu::BindGroup,
    ) {
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let pass = ("Shader Drawn Ahead", &target.view, clear);
        let draw = (prepared, split);
        let passes = self.encode_prepared_rows(recorder, device, (target, pass), draw, texture);
        recorder.record_passes(passes);
    }
}
