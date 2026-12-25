// Draws of an app's shader that take the GPU too long for one submit: rows
// of the quad, each in a pass and a submit of its own.

use cranpose_ui_graphics::RuntimeShader;

use super::{EffectRenderer, PreparedShaderDraw, QuadPlacement};
use crate::{
    draw_cost::DrawSplit,
    draw_pass::TrackedPass,
    frame_graph::FrameCommandRecorder,
    gpu_target::AtlasViewportBounds,
    render::TargetRect,
    scissor::{intersect_target_rects, scissor_in_target},
};

pub(crate) type QuadPass<'a> = (
    &'static str,
    &'a wgpu::TextureView,
    wgpu::LoadOp<wgpu::Color>,
);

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
        if !self.shader_cache.may_split() {
            return None;
        }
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
        let (label, view, mut load_op) = pass;
        let split = if self.shader_cache.may_split() {
            let area = scissor.unwrap_or_else(|| {
                let target = view.texture();
                (0, 0, target.width(), target.height())
            });
            self.shader_cache.split(shader, area)
        } else {
            None
        };
        let mut part = 0;
        loop {
            {
                let mut pass = recorder.begin_color_pass(label, view, load_op);
                bind(&mut pass);
                let rows = split.as_ref().map(|split| split.rows(part));
                if let Some((x, y, width, height)) = rows.or(scissor) {
                    pass.set_scissor_rect(x, y, width, height);
                }
                pass.draw(0..4, 0..1);
            }
            let Some(split) = &split else { return };
            recorder.cut(device, &split.clock);
            part += 1;
            if part == split.parts {
                // The caller counts one.
                return recorder.record_passes(part - 1);
            }
            load_op = wgpu::LoadOp::Load;
        }
    }

    // Draws `prepared` in the parts of its split into a pass of their own
    // each over `target`. Returns the passes encoded.
    #[cold]
    #[inline(never)]
    pub(crate) fn encode_prepared_rows<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        device: &wgpu::Device,
        ((label, view, load_op), viewport, bounds): (QuadPass<'_>, (u32, u32), AtlasViewportBounds),
        prepared: &PreparedShaderDraw,
        texture: &wgpu::BindGroup,
    ) -> u32 {
        let Some(split) = &prepared.split else {
            return 0;
        };
        for part in 0..split.parts {
            let mut raw_pass = recorder.begin_color_pass(label, view, load_op);
            let mut pass = TrackedPass::new(&mut raw_pass, viewport, bounds);
            self.draw_prepared_shader_rect(&mut pass, prepared, texture, split.rows(part));
            drop(pass);
            drop(raw_pass);
            recorder.cut(device, &split.clock);
        }
        split.parts
    }
}
