// Draws of an app's shader that take the GPU too long for one submit: rows
// of the quad, each in a pass and a submit of its own.

use cranpose_ui_graphics::RuntimeShader;

use super::{EffectRenderer, PreparedShaderDraw, QuadPlacement};
use crate::{
    anv_fast_clear::AnvFastClear,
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
        let split = if self.shader_cache.may_split() {
            let area = scissor.unwrap_or_else(|| {
                let target = pass.1.texture();
                (0, 0, target.width(), target.height())
            });
            self.shader_cache.split(shader, area)
        } else {
            None
        };
        let parts = (split.as_ref(), scissor);
        let gpu = (device, &self.anv_fast_clear);
        let passes = encode_parts(recorder, gpu, pass, parts, &mut |pass, rows| {
            bind(pass);
            if let Some((x, y, width, height)) = rows {
                pass.set_scissor_rect(x, y, width, height);
            }
            pass.draw(0..4, 0..1);
        });
        // The caller counts one.
        recorder.record_passes(passes - 1);
    }

    // Draws `prepared` in the parts of its split, in a pass of its own each.
    // Returns the passes encoded.
    #[cold]
    #[inline(never)]
    pub(crate) fn encode_prepared_rows<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        device: &wgpu::Device,
        (pass, viewport, bounds): (QuadPass<'_>, (u32, u32), AtlasViewportBounds),
        prepared: &PreparedShaderDraw,
        texture: &wgpu::BindGroup,
    ) -> u32 {
        let whole = prepared.scissor_in(viewport);
        let parts = (prepared.split.as_deref(), Some(whole));
        let gpu = (device, &self.anv_fast_clear);
        encode_parts(recorder, gpu, pass, parts, &mut |pass, rows| {
            let mut pass = TrackedPass::new(pass, viewport, bounds);
            let rows = rows.unwrap_or(whole);
            self.draw_prepared_shader_rect(&mut pass, prepared, texture, rows);
        })
    }
}

// Runs `draw` with the rows of each part of `split`, in a pass and a submit
// of its own each. A draw that stays whole is one part, in the pass alone and
// with `whole`. Returns the passes encoded.
fn encode_parts<C: FrameCommandRecorder>(
    recorder: &mut C,
    (device, fast_clear): (&wgpu::Device, &AnvFastClear),
    (label, view, mut load_op): QuadPass<'_>,
    (split, whole): (Option<&DrawSplit>, Option<TargetRect>),
    draw: &mut dyn FnMut(&mut wgpu::RenderPass<'_>, Option<TargetRect>),
) -> u32 {
    let mut part = 0;
    loop {
        let rows = split.map(|split| split.rows(part));
        // The parts after it blend over the clear in other submits.
        let clear = split.map(|_| fast_clear.prepare_whole(device, view.texture(), load_op));
        let mut pass = recorder.begin_color_pass(label, view, load_op);
        if let Some(clear) = &clear {
            fast_clear.draw_whole(&mut pass, clear);
        }
        draw(&mut pass, rows.or(whole));
        drop(pass);
        part += 1;
        let Some(split) = split else { return part };
        recorder.cut(device, &split.clock);
        if part == split.parts {
            return part;
        }
        load_op = wgpu::LoadOp::Load;
    }
}
