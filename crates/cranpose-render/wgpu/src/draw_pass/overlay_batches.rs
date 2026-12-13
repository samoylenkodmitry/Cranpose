use cranpose_ui_graphics::BlendMode;

use super::{Batch, HeldCmds, PassPrep, SegmentBinding};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::{GlyphDrawCmd, GpuRenderer, ViewportUniformParams},
};

// A glyph batch later glyphs may join: the binding slot it draws under,
// and its place in a pass with a depth buffer.
#[derive(Clone, Copy)]
pub(super) struct GlyphBatchPlace {
    binding: usize,
    place: Option<u32>,
}

// Claims the viewport slots of the retained runs among `cmds`, drawn in a
// glyph batch at `place`: their glyphs take the batch's depth, as its
// shared glyphs do.
fn place_retained_runs(renderer: &mut GpuRenderer, cmds: &mut [GlyphDrawCmd], place: Option<u32>) {
    let depth_base = place.map(|place| place as f32);
    for cmd in cmds {
        cmd.place(
            depth_base,
            &mut renderer.viewport_uniforms,
            &renderer.pipelines,
        );
    }
}

// The uniform slot of a batch drawn under `viewport` at `place`, `None` in
// a pass without a depth buffer.
fn slot_at(
    renderer: &mut GpuRenderer,
    binding: SegmentBinding,
    viewport: ViewportUniformParams,
    place: Option<u32>,
) -> usize {
    match place {
        Some(place)
            if viewport == binding.bound
                && (place as f32).to_bits() == binding.bound.depth_base.to_bits() =>
        {
            binding.uniform_slot
        }
        Some(place) => renderer.viewport_uniforms.claim_viewport(
            &renderer.pipelines,
            ViewportUniformParams {
                depth_base: place as f32,
                ..viewport
            },
        ),
        None if viewport == binding.bound => binding.uniform_slot,
        None => renderer
            .viewport_uniforms
            .claim_viewport(&renderer.pipelines, viewport),
    }
}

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
        let place = self.place(base);
        slot_at(renderer, binding, viewport, place)
    }

    // The place in the pass's order of a batch placed at `base`, or next in
    // it without a base; `None` in a pass without a depth buffer.
    fn place(&mut self, base: Option<u32>) -> Option<u32> {
        self.depth
            .is_on()
            .then(|| base.unwrap_or_else(|| self.next_place()))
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
        (held, glyph_cmds): (HeldCmds, &mut [GlyphDrawCmd]),
        base: Option<u32>,
    ) {
        if let Some(cmds) = held.glyphs {
            self.push_glyphs(renderer, binding, (cmds, glyph_cmds), base);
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
        (cmds, glyph_cmds): (std::ops::Range<usize>, &mut [GlyphDrawCmd]),
        base: Option<u32>,
    ) {
        let joined = self
            .overlay_glyphs
            .filter(|last| base.is_none() && last.binding == binding.uniform_slot);
        if let Some(joined) = joined
            && let Some(Batch::Glyphs { cmds: last, .. }) = self.batches.last_mut()
            && last.end == cmds.start
        {
            last.end = cmds.end;
            place_retained_runs(renderer, &mut glyph_cmds[cmds], joined.place);
            return;
        }
        let place = self.place(base);
        let uniform_slot = slot_at(renderer, binding, binding.bound, place);
        self.overlay_glyphs = Some(GlyphBatchPlace {
            binding: binding.uniform_slot,
            place,
        });
        place_retained_runs(renderer, &mut glyph_cmds[cmds.clone()], place);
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
