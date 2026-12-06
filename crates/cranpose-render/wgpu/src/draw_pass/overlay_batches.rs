use cranpose_ui_graphics::BlendMode;

use super::{Batch, HeldCmds, PassPrep, SegmentBinding};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::{GpuRenderer, ViewportUniformParams},
};

// The glyph and image batches drawn over a pass's shapes, and their places
// in a pass with a depth buffer.
impl<C: FrameCommandRecorder> PassPrep<'_, '_, C> {
    /// The uniform slot a batch of overlays drawn under `viewport` binds.
    /// In a pass with a depth buffer it places them at `base` in the pass's
    /// order, or next in it without a base, so later opaque interiors hide
    /// them and earlier ones do not; otherwise it is the binding's own slot
    /// when that binds `viewport`.
    pub(super) fn placed_slot(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        viewport: ViewportUniformParams,
        base: Option<u32>,
    ) -> usize {
        if self.depth.is_on() {
            let base = base.unwrap_or_else(|| self.next_place());
            renderer.viewport_uniforms.claim_viewport(
                &renderer.pipelines,
                ViewportUniformParams {
                    depth_base: base as f32,
                    ..viewport
                },
            )
        } else if viewport == binding.bound {
            binding.uniform_slot
        } else {
            renderer
                .viewport_uniforms
                .claim_viewport(&renderer.pipelines, viewport)
        }
    }

    pub(super) fn next_place(&mut self) -> u32 {
        let place = self.depth_seq;
        self.depth_seq = place.saturating_add(1);
        place
    }

    pub(super) fn composite_place(&mut self) -> Option<u32> {
        self.depth.is_on().then(|| self.next_place())
    }

    /// Pushes the held glyphs, then the held images, placed in a pass with
    /// a depth buffer at `base` or next in its order.
    pub(super) fn push_held(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        held: HeldCmds,
        base: Option<u32>,
    ) {
        if let Some(cmds) = held.glyphs {
            self.push_glyphs(renderer, binding, cmds, base);
        }
        if let Some((cmds, viewport)) = held.images {
            self.push_images(
                renderer,
                (binding, viewport),
                cmds,
                (BlendMode::SrcOver, base),
            );
        }
    }

    /// Pushes glyph commands, joining the last glyph batch when they follow
    /// its commands under the same binding and nothing places them.
    pub(super) fn push_glyphs(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        cmds: std::ops::Range<usize>,
        base: Option<u32>,
    ) {
        let continues = base.is_none() && self.overlay_segment == Some(binding.uniform_slot);
        if let Some(Batch::Glyphs { cmds: last, .. }) = self.batches.last_mut()
            && continues
            && last.end == cmds.start
        {
            last.end = cmds.end;
            return;
        }
        let uniform_slot = self.placed_slot(renderer, binding, binding.bound, base);
        self.overlay_segment = Some(binding.uniform_slot);
        self.batches.push(Batch::Glyphs {
            cmds,
            uniform_slot,
            scissor: binding.scissor,
        });
    }

    /// Pushes image commands drawn under `viewport`, joining the last image
    /// batch when they are src-over and follow its commands under the same
    /// binding and viewport and nothing places them.
    pub(super) fn push_images(
        &mut self,
        renderer: &mut GpuRenderer,
        (binding, viewport): (SegmentBinding, ViewportUniformParams),
        cmds: std::ops::Range<usize>,
        (blend_mode, base): (BlendMode, Option<u32>),
    ) {
        if cmds.is_empty() {
            return;
        }
        let continues = base.is_none()
            && blend_mode == BlendMode::SrcOver
            && self.overlay_images == Some(viewport);
        if let Some(Batch::Images {
            cmds: last,
            blend_mode: BlendMode::SrcOver,
            ..
        }) = self.batches.last_mut()
            && continues
            && last.end == cmds.start
        {
            last.end = cmds.end;
            return;
        }
        let uniform_slot = self.placed_slot(renderer, binding, viewport, base);
        self.overlay_images = Some(viewport);
        self.batches.push(Batch::Images {
            cmds,
            blend_mode,
            uniform_slot,
            scissor: binding.scissor,
        });
    }
}
