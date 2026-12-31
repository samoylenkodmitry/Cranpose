use cranpose_ui_graphics::BlendMode;

use super::{
    Batch, PassPrep, PassScratch, ResolvedComposite, ResolvedCompositeKind, SegmentRun,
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

struct CompositeStart {
    slot: CompositeSlot,
    dest: BlitDest,
    scissor: Option<TargetRect>,
    place: Option<u32>,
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

    fn prepare_composite_lane(
        &mut self,
        renderer: &mut GpuRenderer,
        reach: Option<TargetRect>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Option<u32> {
        let Some(reach) = reach else {
            return self.open_place(renderer).filter(|_| self.depth.is_on());
        };
        if self.held.full() || self.held.overlaps(reach) {
            return self.draw_held(renderer, run.binding, scratch);
        }
        self.unpainted.follow_shadow();
        if self.unpainted.misses(reach) {
            self.place_ahead(renderer).filter(|_| self.depth.is_on())
        } else {
            self.cut_open_chunk(renderer, run.binding)
                .filter(|_| self.depth.is_on())
        }
    }

    fn start_composite(
        &mut self,
        renderer: &mut GpuRenderer,
        composite: &'s ResolvedComposite,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<Option<CompositeStart>, String> {
        let offset = run.segment.offset;
        let own = composite
            .scissor
            .and_then(|s| scissor_in_target(s, self.target_size(), offset));
        // Only a source-over blit can pass the draws it misses. Other
        // composites end the batch even when their clip is empty.
        let src_over = matches!(&composite.kind, ResolvedCompositeKind::Blit { blend_mode, .. }
            if supported_layer_blend_mode(*blend_mode) == BlendMode::SrcOver);
        let mut place = if src_over {
            None
        } else {
            self.draw_held(renderer, run.binding, scratch)
        };
        let slot = CompositeSlot::next(scratch, run.segment.composites, composite)?;
        let Some(scissor) = intersect_scissors(own, run.segment.scissor)
            .filter(|_| composite.scissor.is_none() || own.is_some())
        else {
            return Ok(None);
        };
        if !src_over && place.is_none() {
            place = self.composite_place();
        }
        Ok(Some(CompositeStart {
            slot,
            dest: BlitDest {
                rect: dest_in_target(composite.dest, offset),
                target: self.target_size(),
            },
            scissor,
            place,
        }))
    }

    pub(super) fn composite_item(
        &mut self,
        renderer: &mut GpuRenderer,
        composite: &'s ResolvedComposite,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(start) = self.start_composite(renderer, composite, run, scratch)? else {
            return Ok(());
        };
        let (slot, scissor, dest) = (start.slot, start.scissor, start.dest);
        let mut place = start.place;
        let offset = run.segment.offset;
        match &composite.kind {
            ResolvedCompositeKind::Blit {
                alpha,
                blend_mode,
                rounded_mask,
                sample_mode,
                source_viewport,
            } => {
                let pixels = dest.pixels(scissor);
                let blend_mode = supported_layer_blend_mode(*blend_mode);
                if blend_mode == BlendMode::SrcOver {
                    place = self
                        .prepare_composite_lane(renderer, pixels.reach, run, scratch)
                        .or_else(|| self.composite_place());
                }
                let item = CompositeBatchItem {
                    source: composite.source.as_ref(),
                    alpha: *alpha,
                    scissor,
                    rounded_mask: mask_in_target(*rounded_mask, offset),
                    blend_mode,
                    dest_viewport: Some(dest),
                    source_viewport: *source_viewport,
                    sample_mode: *sample_mode,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let to = (&mut *self.recorder, &mut *scratch.layers);
                let prepared = fx.prepare_composite_draw(to, dev, self.load_op, &item, &pixels);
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
            ResolvedCompositeKind::Shader { .. } => {
                let ok =
                    self.shader_item(renderer, (slot, composite), (dest.rect, scissor, offset))?;
                scratch.has_composite |= ok;
            }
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
        Ok(())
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
