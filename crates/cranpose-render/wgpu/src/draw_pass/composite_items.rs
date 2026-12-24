use std::rc::Rc;

use cranpose_ui_graphics::BlendMode;

use super::{
    Batch, PassPrep, PassScratch, ResolvedComposite, ResolvedCompositeKind, SegmentRun,
    batch::CompositeSlot,
    target_space::{dest_in_target, mask_in_target, translate_inverse},
};
use crate::{
    effect_renderer::{
        BlitDest, CompositeBatchItem, CompositeSampleMode, PreparedShaderDraw,
        ProjectiveCompositeItem, QuadPlacement, ShaderCompositeBatchItem,
    },
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor},
    instant_triangles::{InstantBlend, InstantDraw, LayerTexels},
    pending_pipelines::PendingPipeline,
    render::{GpuRenderer, TargetRect, blend_modes::supported_layer_blend_mode},
    scissor::{intersect_scissors, intersect_target_rects, scissor_in_target},
};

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

    pub(super) fn prepare_composite_lane(
        &mut self,
        renderer: &mut GpuRenderer,
        composite: &ResolvedComposite,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Option<u32> {
        let ResolvedCompositeKind::Blit { blend_mode, .. } = &composite.kind else {
            return self.draw_held(renderer, run.binding, scratch);
        };
        if supported_layer_blend_mode(*blend_mode) != BlendMode::SrcOver {
            return self.draw_held(renderer, run.binding, scratch);
        }
        let offset = run.segment.offset;
        let own = composite
            .scissor
            .and_then(|s| scissor_in_target(s, self.target_size(), offset));
        let Some(scissor) = intersect_scissors(own, run.segment.scissor)
            .filter(|_| composite.scissor.is_none() || own.is_some())
        else {
            return self.open_place(renderer).filter(|_| self.depth.is_on());
        };
        let dest = dest_in_target(composite.dest, offset);
        let reach =
            scissor_in_target(dest, self.target_size(), [0.0, 0.0]).and_then(
                |rect| match scissor {
                    Some(scissor) => intersect_target_rects(rect, scissor),
                    None => Some(rect),
                },
            );
        let Some(reach) = reach else {
            return self.open_place(renderer).filter(|_| self.depth.is_on());
        };
        if self.held.full() || self.held.overlaps(reach) {
            return self.draw_held(renderer, run.binding, scratch);
        }
        self.unpainted.follow_shadow();
        if self.unpainted.misses(reach) {
            self.open_place(renderer).filter(|_| self.depth.is_on())
        } else {
            self.cut_open_chunk(renderer, run.binding)
                .filter(|_| self.depth.is_on())
        }
    }

    pub(super) fn composite_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (composite, held): (&'s ResolvedComposite, Option<u32>),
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
        let dest = dest_in_target(composite.dest, offset);
        let place = held.or_else(|| self.composite_place());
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
                        rect: dest,
                        target: self.target_size(),
                    }),
                    source_viewport: *source_viewport,
                    sample_mode: *sample_mode,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let prepared = fx.prepare_composite_draw(self.recorder, dev, self.load_op, &item);
                let stand_in = fx.composite_stand_in(dev, &prepared);
                let (inst, layer) = (
                    &mut scratch.instant,
                    (Batch::Composite(slot, prepared), stand_in),
                );
                let pushed = self.push_layer((renderer, run), layer, (scissor, place), || {
                    let texels = LayerTexels::new(&composite.source, *source_viewport);
                    inst.lay_composite(composite.dest, texels, *alpha)
                });
                scratch.composite_draws += u32::from(pushed);
            }
            ResolvedCompositeKind::Shader { .. } => {
                let place = (dest, scissor, offset);
                let ok = self.shader_item(renderer, (slot, composite), place, scratch)?;
                scratch.composite_draws += u32::from(ok);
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
        scratch: &mut PassScratch,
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
        if prepared.split.is_some() {
            return self.draw_shader_ahead(renderer, composite, &prepared, scratch);
        }
        self.batches.push(Batch::Shader(slot, prepared));
        Ok(true)
    }

    // Draws the shader of `composite`, which takes the GPU too long for one
    // submit, into a target of its own before the pass begins: no submit ends
    // within a pass. The pass then draws the target's pixels as they are.
    // Returns whether the pass has the draw.
    #[cold]
    #[inline(never)]
    fn draw_shader_ahead(
        &mut self,
        renderer: &mut GpuRenderer,
        composite: &ResolvedComposite,
        prepared: &PreparedShaderDraw,
        scratch: &mut PassScratch,
    ) -> Result<bool, String> {
        let (Some(split), Some(texture)) = (&prepared.split, composite.source.cached_bind_group())
        else {
            return Err("a shader drawn ahead without its input".to_string());
        };
        if !renderer.effect_renderer.shows_draws_ahead(&renderer.device) {
            return Ok(false);
        }
        let (width, height) = self.target_size();
        let format = renderer.pipelines.composition_format;
        let descriptor =
            FrameTextureDescriptor::render_attachment("Shader Ahead", width, height, format);
        let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
        let painted = self.recorder.acquire_transient_offscreen(dev, descriptor);
        fx.draw_ahead(self.recorder, dev, &painted, (prepared, split), texture);
        let item = CompositeBatchItem {
            source: &painted,
            alpha: 1.0,
            scissor: prepared.scissor(),
            rounded_mask: None,
            blend_mode: BlendMode::SrcOver,
            dest_viewport: None,
            source_viewport: None,
            sample_mode: CompositeSampleMode::Nearest,
            depth: None,
        };
        let draw = fx.prepare_composite_draw(self.recorder, dev, self.load_op, &item);
        self.batches
            .push(Batch::Ahead(Box::new((Rc::clone(&painted), draw))));
        scratch.ahead.push((descriptor, painted));
        Ok(true)
    }
}
