use cranpose_ui_graphics::BlendMode;

use super::{
    Batch, HeldLayer, PassPrep, PassScratch, ResolvedComposite, ResolvedCompositeKind, SegmentRun,
    batch::CompositeSlot,
    target_space::{dest_in_target, mask_in_target, translate_inverse},
};
use crate::{
    effect_renderer::{
        BlitDest, CompositeBatchItem, ProjectiveCompositeItem, QuadPlacement,
        ShaderCompositeBatchItem,
    },
    frame_graph::FrameCommandRecorder,
    instant_triangles::{InstantBlend, InstantDraw, LayerTexels},
    pending_pipelines::PendingPipeline,
    render::{GpuRenderer, TargetRect, blend_modes::supported_layer_blend_mode},
    scissor::{intersect_scissors, scissor_in_target},
};

// The rect around what a composite of `kind` over `dest` colours, when it
// lies src-over on what is beneath it, as a draw moved past others must.
fn src_over_rect(
    kind: &ResolvedCompositeKind,
    dest: (f32, f32, f32, f32),
) -> Option<(f32, f32, f32, f32)> {
    let src_over = |mode| supported_layer_blend_mode(mode) == BlendMode::SrcOver;
    match kind {
        ResolvedCompositeKind::Blit { blend_mode, .. } if src_over(*blend_mode) => Some(dest),
        ResolvedCompositeKind::Projective {
            dest, blend_mode, ..
        } if src_over(*blend_mode) => {
            let corners = dest.corners();
            let low = |axis: usize| {
                corners
                    .iter()
                    .fold(f32::INFINITY, |low, at| low.min(at[axis]))
            };
            let high = |axis: usize| {
                corners
                    .iter()
                    .fold(f32::NEG_INFINITY, |high, at| high.max(at[axis]))
            };
            let (x, y) = (low(0), low(1));
            Some((x, y, high(0) - x, high(1) - y))
        }
        _ => None,
    }
}

// The composites a pass draws among its items: layer surfaces blitted, turned
// in space or drawn through an app's shader.
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    // Pushes `composite`, or `stand_in` instant triangles while its pipeline compiles.
    fn push_layer(
        &mut self,
        (renderer, run): (&mut GpuRenderer, &SegmentRun<'s, '_>),
        (composite, stand_in): (Batch, Option<(InstantBlend, PendingPipeline)>),
        (scissor, place): (Option<TargetRect>, Option<u32>),
        lay: impl FnOnce() -> std::ops::Range<u32>,
    ) -> bool {
        let pipelines = &renderer.pipelines;
        let Some((blend, waiting)) = pipelines.take_composite_stand_in(self.depth, stand_in) else {
            self.batches.push(composite);
            return true;
        };
        let slot = composite.composite_slot();
        let uniform_slot = self.placed_slot(renderer, run.binding, run.binding.bound, place);
        let draw = InstantDraw::layer(uniform_slot, blend, lay(), scissor, waiting);
        self.batches.push(Batch::Instant(slot, draw));
        false
    }

    // Draws `composite`, a layer's pixels. One that lies over a held draw or an
    // unpainted shape waits in the lane over them, so the badge of each card
    // of a list leaves the cards' draws to join. One drawn through a shader
    // or a blend mode of its own draws after everything held.
    pub(super) fn composite_item(
        &mut self,
        renderer: &mut GpuRenderer,
        composite: &'s ResolvedComposite,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let slot = CompositeSlot::next(scratch, run.segment.composites, composite)?;
        let offset = run.segment.offset;
        let own = composite
            .scissor
            .and_then(|s| scissor_in_target(s, self.target_size(), offset));
        let Some(scissor) = intersect_scissors(own, run.segment.scissor)
            .filter(|_| composite.scissor.is_none() || own.is_some())
        else {
            return Ok(());
        };
        let Some(rect) = src_over_rect(&composite.kind, composite.dest) else {
            let place = self.draw_held(renderer, run.binding, scratch);
            if matches!(composite.kind, ResolvedCompositeKind::Shader { .. }) {
                let dest = dest_in_target(composite.dest, offset);
                let ok = self.shader_item(renderer, (slot, composite), (dest, scissor, offset))?;
                scratch.has_composite |= ok;
            } else {
                self.push_composite(renderer, (composite, slot, scissor), place, run, scratch);
            }
            return Ok(());
        };
        let dest = BlitDest {
            rect: dest_in_target(rect, offset),
            target: self.target_size(),
        };
        let Some(reach) = dest.pixels(scissor) else {
            return Ok(());
        };
        let place = if self.held.full() {
            self.draw_held(renderer, run.binding, scratch)
        } else {
            self.unpainted.follow_shadow();
            if self.held.overlaps(reach) || !self.unpainted.misses(reach) {
                self.held.hold_layer(reach);
                self.held_layers
                    .push(HeldLayer::new((composite, slot, scissor), run));
                return Ok(());
            }
            self.place_ahead(renderer).filter(|_| self.depth.is_on())
        };
        self.push_composite(renderer, (composite, slot, scissor), place, run, scratch);
        Ok(())
    }

    // Draws the layers held over the other held draws, which are drawn, at
    // `place` or next in the pass's order.
    pub(super) fn draw_layers(
        &mut self,
        renderer: &mut GpuRenderer,
        place: Option<u32>,
        scratch: &mut PassScratch,
    ) {
        if self.held_layers.is_empty() {
            return;
        }
        let mut layers = std::mem::take(&mut self.held_layers);
        for layer in layers.drain(..) {
            let run = layer.as_run();
            let composite = (layer.composite, layer.slot, layer.scissor);
            self.push_composite(renderer, composite, place, &run, scratch);
        }
        self.held_layers = layers;
    }

    // Prepares `composite`, blitted or turned in space, within `scissor`.
    fn push_composite(
        &mut self,
        renderer: &mut GpuRenderer,
        (composite, slot, scissor): (&'s ResolvedComposite, CompositeSlot, Option<TargetRect>),
        place: Option<u32>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) {
        let offset = run.segment.offset;
        let place = place.or_else(|| self.composite_place());
        match &composite.kind {
            ResolvedCompositeKind::Blit {
                alpha,
                blend_mode,
                rounded_mask,
                sample_mode,
                source_viewport,
            } => {
                let item = CompositeBatchItem {
                    source: composite.source.as_ref(),
                    alpha: *alpha,
                    scissor,
                    rounded_mask: mask_in_target(*rounded_mask, offset),
                    blend_mode: supported_layer_blend_mode(*blend_mode),
                    dest_viewport: Some(BlitDest {
                        rect: dest_in_target(composite.dest, offset),
                        target: self.target_size(),
                    }),
                    source_viewport: *source_viewport,
                    sample_mode: *sample_mode,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let to = (&mut *self.recorder, &mut *scratch.layers);
                let prepared = fx.prepare_composite_draw(to, dev, self.load_op, &item);
                let stand_in = fx.composite_stand_in(dev, &prepared);
                let (inst, layer) = (
                    &mut scratch.instant,
                    (Batch::Composite(slot, prepared), stand_in),
                );
                let pushed = self.push_layer((renderer, run), layer, (scissor, place), || {
                    let texels = LayerTexels::new(&composite.source, *source_viewport);
                    inst.lay_composite(composite.dest, texels, *alpha)
                });
                scratch.has_composite |= pushed;
            }
            ResolvedCompositeKind::Shader { .. } => {}
            ResolvedCompositeKind::Projective {
                dest,
                inverse,
                alpha,
                blend_mode,
                rounded_mask,
                sample_mode,
                source_region,
            } => {
                let item = ProjectiveCompositeItem {
                    source: composite.source.as_ref(),
                    source_region: *source_region,
                    viewport: self.target_size(),
                    dest_strip: dest.strip().map(|[x, y]| [x - offset[0], y - offset[1]]),
                    dest_corners: dest.corners().len() as u32,
                    inverse: translate_inverse(*inverse, offset),
                    alpha: *alpha,
                    blend_mode: supported_layer_blend_mode(*blend_mode),
                    sample_mode: *sample_mode,
                    rounded_mask: *rounded_mask,
                    scissor,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let prepared = fx.prepare_projective_composite_draw(self.recorder, dev, &item);
                let stand_in = fx.projective_stand_in(dev, &prepared);
                let (inst, layer) = (
                    &mut scratch.instant,
                    (Batch::Projective(slot, prepared), stand_in),
                );
                let _pushed = self.push_layer((renderer, run), layer, (scissor, place), || {
                    let strip = &dest.strip()[..dest.corners().len()];
                    let texels = LayerTexels::new(&composite.source, *source_region);
                    inst.lay_projective(strip, (*inverse, texels), *alpha)
                });
            }
        }
    }

    // Prepares `composite`, drawn through its runtime shader, over `dest`
    // within `scissor`, both in the target, which starts `offset` into the
    // segment's device space. Out of line: few composites have a shader.
    #[inline(never)]
    fn shader_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (slot, composite): (CompositeSlot, &'s ResolvedComposite),
        (dest, scissor, offset): ((f32, f32, f32, f32), Option<TargetRect>, [f32; 2]),
    ) -> Result<bool, String> {
        let ResolvedCompositeKind::Shader {
            shader,
            layer_pixel_rect,
            source_region,
            source_logical_size,
            substrate_regions,
            rounded_mask,
            alpha,
        } = &composite.kind
        else {
            return Ok(false);
        };
        let Some(placement) = QuadPlacement::in_target(dest, self.target_size()) else {
            return Ok(false);
        };
        let item = ShaderCompositeBatchItem {
            source: composite.source.as_ref(),
            shader: shader.as_ref(),
            layer_pixel_rect: *layer_pixel_rect,
            source_region: *source_region,
            source_logical_size: *source_logical_size,
            substrate_regions: *substrate_regions,
            rounded_mask: mask_in_target(*rounded_mask, offset),
            alpha: *alpha,
            scissor,
            dest_viewport: dest,
            placement,
        };
        let prepared = renderer
            .effect_renderer
            .prepare_shader_draw(self.recorder, &renderer.device, &item)
            .ok_or_else(|| "shader composite preparation failed".to_string())?;
        self.batches.push(Batch::Shader(slot, prepared));
        Ok(true)
    }
}
