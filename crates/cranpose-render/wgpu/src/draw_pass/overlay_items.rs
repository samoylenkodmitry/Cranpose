use std::{iter::Peekable, ops::Range};

use cranpose_ui_graphics::{BlendMode, Rect};

use super::{
    Batch, GlyphLane, Item, PassItems, PassPrep, PassScratch, SegmentRun, overlay_batches::slot_at,
};
use crate::{
    frame_graph::FrameCommandRecorder,
    instant_triangles::InstantDraw,
    render::{
        GlyphCmdSink, GlyphDrawCmd, GpuRenderer, TargetRect,
        blend_modes::supported_layer_blend_mode,
    },
    rrect_shadow::{ShadowInstance, append_shadow_instances},
    scene::TextDraw,
    scissor::target_rect_union,
};

// The items drawn beside the arena chunk's shapes: images and texts, held
// over them, and runs of round rect shadows.
// Where a run of round rect shadows draws among the pass's draws.
enum ShadowLane {
    // After the held draws, which it overlaps.
    AfterHeld,
    // Ahead of the open chunk's records since its last cut, which it misses.
    Ahead,
    // After the open chunk's paint so far.
    AfterPaint,
}

#[expect(clippy::multiple_inherent_impl, reason = "overlays in their file")]
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    /// Places the images starting a run of items: a src-over image is held
    /// beside the held glyphs, an image of another blend mode draws what is
    /// held and starts a batch of the images after it that share its mode.
    pub(super) fn image_items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<PassItems<'s>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(Item::Image(index)) = items.peek() else {
            unreachable!("an image run starts at an image");
        };
        let image = run.segment.scene.image(*index);
        if supported_layer_blend_mode(image.blend_mode) != BlendMode::SrcOver {
            self.flush(renderer, run.binding, scratch);
            return self.image_run(renderer, items, run, scratch);
        }
        items.next();
        let viewport = run.image_viewport();
        if self.held.full()
            || self
                .held
                .image_viewport()
                .is_some_and(|held| held != viewport)
        {
            self.draw_held(renderer, run.binding, scratch);
        }
        let mark = scratch.image_mark();
        let mut parts = renderer.draw_parts();
        let images = (parts.images, &mut parts.upload);
        scratch.images.push_image_draw(image, run.space(), images)?;
        scratch.place_images(mark, run);
        if let Some(bounds) = scratch
            .images
            .cmds
            .get(mark.cmds)
            .map(crate::render::ImageDrawCmd::bounds)
        {
            if self.held.overlaps_behind(bounds) {
                self.draw_held(renderer, run.binding, scratch);
            }
            self.held
                .hold_image(mark.cmds..scratch.images.cmds.len(), viewport, bounds);
        }
        Ok(())
    }

    fn image_run(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<PassItems<'s>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(Item::Image(first)) = items.peek() else {
            unreachable!("image run starts at an image");
        };
        let scene = run.segment.scene;
        let blend_mode = supported_layer_blend_mode(scene.image(*first).blend_mode);
        let mark = scratch.image_mark();
        while let Some(&Item::Image(index)) = items.peek() {
            if supported_layer_blend_mode(scene.image(index).blend_mode) != blend_mode {
                break;
            }
            items.next();
            let image = scene.image(index);
            let mut parts = renderer.draw_parts();
            let images = (parts.images, &mut parts.upload);
            scratch.images.push_image_draw(image, run.space(), images)?;
        }
        scratch.place_images(mark, run);
        self.push_images(
            renderer,
            (run.binding, run.image_viewport()),
            mark.cmds..scratch.images.cmds.len(),
            (blend_mode, None),
        );
        Ok(())
    }

    // Draws a run of round rect shadows as one instanced batch. The held
    // draws they overlap draw first; the others stay held, as they do past
    // shapes they do not overlap, so the shadow under each card of a list
    // leaves its text and images to join those of the next cards. Shadows
    // that miss the open chunk's records since its last cut draw ahead of
    // them, which then paint with the next cards' shapes; else the chunk's
    // paint so far draws first.
    pub(super) fn shadow_run(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<PassItems<'s>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) {
        let start = scratch.shadow_instances.len();
        let (lane, reach) = self.take_shadows(items, run, &mut scratch.shadow_instances);
        let end = scratch.shadow_instances.len();
        if start == end {
            return;
        }
        let instances = start as u32..end as u32;
        let ahead = matches!(lane, ShadowLane::Ahead);
        if ahead && let Some(joined) = self.join_shadows_ahead(run, instances.clone(), reach) {
            let place = scratch.shadow_instances[joined as usize].place;
            return ShadowInstance::put(&mut scratch.shadow_instances[start..end], place);
        }
        let place = match lane {
            ShadowLane::AfterHeld => self.draw_held(renderer, run.binding, scratch),
            ShadowLane::Ahead => self.place_ahead(renderer).filter(|_| self.depth.is_on()),
            ShadowLane::AfterPaint => self
                .cut_open_chunk(renderer, run.binding)
                .filter(|_| self.depth.is_on()),
        };
        self.unpainted.follow_shadow();
        let place = self.place(place);
        let scissor = run.segment.scissor;
        if let Some(waiting) = renderer.pipelines.shadows_stand_in(self.depth) {
            let uniform_slot = slot_at(renderer, run.binding, run.viewport, place);
            let parts = scratch.shadow_instances[start..end].iter();
            let indices = scratch.instant.lay_shadows(parts.map(ShadowInstance::part));
            let draw = InstantDraw::shadows(uniform_slot, indices, scissor, waiting);
            return self.batches.push(Batch::Instant(None, draw));
        }
        if let Some(place) = place {
            ShadowInstance::put(&mut scratch.shadow_instances[start..end], place as f32);
        }
        let uniform_slot = slot_at(renderer, run.binding, run.viewport, None);
        if ahead {
            self.unpainted.draw_shadows(uniform_slot, run.viewport);
        }
        self.batches.push(Batch::Shadows {
            instances,
            uniform_slot,
            scissor,
            reach,
        });
    }

    // Appends the instances of the run of shadows at the head of `items`
    // and says where they draw: after the held draws they overlap, ahead of
    // the open chunk's records since its last cut when they miss them, else
    // after the chunk's paint so far. Returns the pixels they can colour too.
    fn take_shadows(
        &self,
        items: &mut Peekable<PassItems<'s>>,
        run: &SegmentRun<'s, '_>,
        instances: &mut Vec<ShadowInstance>,
    ) -> (ShadowLane, Option<TargetRect>) {
        let scale = run.segment.scale;
        let mut clear = !self.held.full();
        let mut ahead = true;
        let mut reached = None;
        while let Some(&Item::RRectShadow(draw)) = items.peek() {
            items.next();
            let area = append_shadow_instances(draw, (scale, run.segment.transform), instances);
            let Some(reach) = area.and_then(|area| run.viewport.quad_pixels(area)) else {
                continue;
            };
            clear = clear && !self.held.overlaps(reach);
            ahead = ahead && self.unpainted.misses(reach);
            reached = Some(reached.map_or(reach, |before| target_rect_union(before, reach)));
        }
        let lane = match (clear, ahead) {
            (false, _) => ShadowLane::AfterHeld,
            (true, true) => ShadowLane::Ahead,
            (true, false) => ShadowLane::AfterPaint,
        };
        (lane, reached)
    }

    // Adds the shadow instances `instances`, drawn ahead of the open chunk's
    // records, to the last batch when it holds the shadows drawn ahead of
    // them before under the same viewport and scissor. Returns the first
    // instance of that batch if it did.
    fn join_shadows_ahead(
        &mut self,
        run: &SegmentRun<'s, '_>,
        instances: Range<u32>,
        reach: Option<TargetRect>,
    ) -> Option<u32> {
        let slot = self.unpainted.shadow_slot(run.viewport)?;
        match self.batches.last_mut() {
            Some(Batch::Shadows {
                instances: last,
                uniform_slot,
                scissor,
                reach: reached,
            }) if *uniform_slot == slot
                && *scissor == run.segment.scissor
                && last.end == instances.start =>
            {
                last.end = instances.end;
                *reached = reached
                    .zip(reach)
                    .map(|(before, reach)| target_rect_union(before, reach));
                Some(last.start)
            }
            _ => None,
        }
    }

    /// Draws one text as glyphs when its glyphs are in the atlas, held to
    /// join the previous glyph batch, else as image quads joining the
    /// previous src-over image batch.
    #[inline(never)]
    pub(super) fn text_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (text, geometry): (&'s TextDraw, (Rect, f32)),
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        self.finish_tail_glyph_batch(run.binding, scratch);
        let glyph_start = scratch.glyph_cmds.len();
        let instance_start = scratch.glyph_instances.plain.len();
        let viewport = &run.viewport;
        let merge_from = if viewport.transform.is_identity() {
            self.held
                .front_merge_start(glyph_start, run.slot.as_ref())
                .unwrap_or(glyph_start)
        } else {
            glyph_start
        };
        let mut parts = renderer.draw_parts();
        let mut sink = GlyphCmdSink::with_merge_from(&mut scratch.glyph_cmds, merge_from);
        sink.slot = run.slot.as_ref();
        let drew_glyphs = parts.text.append_text_glyph_draws(
            (text, geometry),
            (viewport, self.depth),
            run.segment.scale,
            &mut scratch.glyph_instances,
            &mut sink,
            &mut parts.upload,
        );
        let merged = sink.merged_packed();
        scratch.place_glyphs((instance_start, glyph_start), run);
        if let Some((xy, wh)) = merged {
            self.held.hold_merged_front_packed(xy, wh);
            return Ok(());
        }
        if drew_glyphs {
            let glyph_end = scratch.glyph_cmds.len();
            if glyph_start < glyph_end {
                let at = (instance_start, glyph_start);
                let mut held = glyph_start..glyph_end;
                match self.held.place_glyphs(&scratch.glyph_cmds[held.clone()]) {
                    GlyphLane::Front => {}
                    GlyphLane::Behind => {
                        let behind = &scratch.glyph_cmds[held];
                        self.held
                            .hold_behind(behind.iter().map(GlyphDrawCmd::bounds));
                        let glyphs = &mut scratch.glyph_instances;
                        glyphs.hold_behind(&mut scratch.glyph_cmds, at);
                        return Ok(());
                    }
                    GlyphLane::Flush => {
                        let glyphs = &mut scratch.glyph_instances;
                        glyphs.park(&mut scratch.glyph_cmds, at);
                        self.draw_held(renderer, run.binding, scratch);
                        held = scratch.glyph_instances.unpark(&mut scratch.glyph_cmds);
                    }
                }
                let added = &scratch.glyph_cmds[held.clone()];
                if added.iter().any(|cmd| !cmd.takes_shared_plain()) {
                    self.held.note_non_plain_front();
                }
                self.held.hold(held, added.iter().map(GlyphDrawCmd::bounds));
            }
            return Ok(());
        }
        self.text_as_image(renderer, text, run, scratch)
    }

    // Draws a text whose glyphs the atlas does not hold. Out of line: few
    // texts are animated or too large for the atlas.
    #[inline(never)]
    fn text_as_image(
        &mut self,
        renderer: &mut GpuRenderer,
        text: &'s TextDraw,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        self.flush(renderer, run.binding, scratch);
        let mark = scratch.image_mark();
        let mut parts = renderer.draw_parts();
        let images = (&mut scratch.images, parts.images);
        parts
            .text
            .append_text_image_draw_cmds(text, run.space(), images, &mut parts.upload)?;
        scratch.place_images(mark, run);
        self.push_images(
            renderer,
            (run.binding, run.image_viewport()),
            mark.cmds..scratch.images.cmds.len(),
            (BlendMode::SrcOver, None),
        );
        Ok(())
    }
}
