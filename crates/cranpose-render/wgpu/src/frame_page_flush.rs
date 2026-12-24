// The page's own passes: the draws and composites up to a z go to the page in
// one pass, over an opaque first op that is cleared to, replayed or kept.

use std::{collections::hash_map::Entry, rc::Rc};

use super::{
    DeviceRect, Flush, FrameExecutor, InPlaceTarget, LAYER_PASS_LABELS, LayerPass, Page,
    composite_z, direct_page, drawn_beneath, ensure_sorted_by_key, fill_template, flush_parts,
    is_transparent_clear, layer_scratch, page_fill_clear, prefix_blit,
};
use crate::{
    draw_pass::{FirstRun, PassSegment, ResolvedComposite, SegmentLayout},
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    layer_cache::{LayerRemoval, Retained},
    opaque_prefix::{OpaquePrefix, PrefixContext, opaque_prefix},
    pending_pipelines::RetainedPixels,
    render::admission_gate::AdmissionGate,
    scene::DrawOp,
};

fn page_context<'a>(pass: &LayerPass<'a>, base: wgpu::LoadOp<wgpu::Color>) -> PrefixContext<'a> {
    PrefixContext {
        scene: pass.layer,
        base,
        page_offset: pass.page.offset,
        page_size: (pass.page.texture.width, pass.page.texture.height),
        scale: pass.scale,
    }
}

// The colour that the page of `pass` will be cleared to for the first of
// `ops`, when the page still waits for its clear and that op's own colour
// differs. A draw of the raw colour may round to another byte than the clear:
// Intel's blend stores 25 for 0.1 where the clear stores 26.
pub(super) fn awaited_page_fill(
    pass: &LayerPass<'_>,
    ops: &[DrawOp],
    composites: &[ResolvedComposite],
) -> Option<[f32; 4]> {
    let base = pass.load_op.filter(|_| pass.page_untouched())?;
    if cranpose_core::DIAGNOSTICS.no_fill_cache.flag() {
        return None;
    }
    let first_in_place_z = pass
        .in_place
        .first()
        .map_or(usize::MAX, |&index| pass.layer.children()[index].z_index);
    page_fill_clear(&page_context(pass, base), ops, composites, first_in_place_z)?
        .snapped_if_changed
}

#[expect(clippy::multiple_inherent_impl, reason = "page passes in its file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Applies the page's pending clear, so a child reading the page through
    // its base finds it cleared.
    pub(super) fn start_page(&mut self, pass: &mut LayerPass<'_>) -> Result<(), String> {
        let Some(load_op) = pass.load_op.take() else {
            return Ok(());
        };
        match self.window_base(&pass.page, load_op) {
            (load_op, Some(fill)) => {
                let base = fill_template(pass.layer.empty(), &fill, &pass.page, pass.scale);
                let segments = pass.page.window_scissors().fill_stack(&base);
                self.renderer
                    .encode_pass(
                        (self.recorder, &mut self.scratch.pass),
                        pass.page.pass_target(),
                        (&segments[..], SegmentLayout::Stacked),
                        load_op,
                        "Window Fill",
                    )
                    .map(drop)
            }
            (load_op, None) => {
                self.renderer
                    .clear_target(self.recorder, pass.page.pass_target().view, load_op);
                Ok(())
            }
        }
    }

    pub(super) fn flush_page(&mut self, pass: &mut LayerPass<'_>, z: usize) -> Result<(), String> {
        let flush_scratch = pass
            .flush
            .take()
            .expect("flush scratch is always present outside flush_page");
        let result = self.flush_page_with(pass, z, flush_scratch);
        flush_scratch.clear();
        pass.flush = Some(flush_scratch);
        result
    }

    fn flush_page_with(
        &mut self,
        pass: &mut LayerPass<'_>,
        z: usize,
        scratch: &mut layer_scratch::LayerFlushScratch,
    ) -> Result<(), String> {
        let ops_src = layer_scratch::prepare_flush(pass, z, scratch);
        let ops = ops_src.as_slice(&scratch.merged_ops, &scratch.release_ops);
        let mut load_op = pass.load_op.take();
        if ops.is_empty()
            && scratch.release_composites.is_empty()
            && scratch.in_place_batch.is_empty()
        {
            if load_op.is_none() {
                pass.drawn_z = pass.drawn_z.max(z);
                return Ok(());
            }
            if z < usize::MAX && pass.beneath.page.is_some() && is_transparent_clear(load_op) {
                pass.load_op = load_op;
                pass.drawn_z = pass.drawn_z.max(z);
                return Ok(());
            }
        }
        let first_z = scratch
            .in_place_batch
            .first()
            .map_or(usize::MAX, |&i| pass.layer.children()[i].z_index);
        let prior = scratch.release_composites.len();
        let first_run_window = match load_op {
            Some(base) => self.reuse_opaque_prefix(
                pass,
                ops,
                base,
                &mut scratch.release_composites,
                &mut load_op,
                first_z,
            )?,
            None => None,
        };
        let flush = Flush {
            ops,
            composites: &scratch.release_composites,
            in_place: &scratch.in_place_batch,
            first_run_window,
        };
        self.encode_flush(pass, flush, load_op.unwrap_or(wgpu::LoadOp::Load))?;
        let replayed = scratch.release_composites.len() - prior;
        // Omit the replayed prefix blit; `draw_ops` already hashes record 0.
        if replayed == 0 && pass.drawn.is_empty() {
            std::mem::swap(pass.drawn, &mut scratch.release_composites);
        } else {
            pass.drawn
                .extend(scratch.release_composites.drain(..).skip(replayed));
        }
        ensure_sorted_by_key(pass.drawn, composite_z);
        pass.drawn_z = pass.drawn_z.max(z);
        Ok(())
    }

    fn encode_flush(
        &mut self,
        pass: &mut LayerPass<'_>,
        flush: Flush<'_>,
        load_op: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<(), String> {
        let target = pass.page.pass_target();
        let (load_op, fill) = self.window_base(&pass.page, load_op);
        let mut segments = if flush.in_place.is_empty() {
            layer_scratch::page_only_segments(pass.layer, &flush, pass.page.offset, pass.scale)
        } else {
            let place = InPlaceTarget {
                scale: pass.scale,
                window: pass.window(),
                size: (target.width, target.height),
                offset: pass.page.offset,
            };
            let (parts, complete) = flush_parts(
                pass.layer,
                flush.ops,
                flush.composites,
                flush.in_place,
                &place,
                self.depth,
            );
            if !complete {
                self.report_nesting_overflow();
            }
            layer_scratch::flush_segments(pass.layer, &parts, &flush, place.offset, pass.scale)
        };
        if pass.page.window.is_some() {
            let scissors = pass.page.window_scissors();
            let base = fill
                .as_ref()
                .map(|f| fill_template(pass.layer.empty(), f, &pass.page, pass.scale));
            self.scratch.window_cut.cut_with_fills(
                &mut segments,
                scissors.as_slice(),
                target,
                base.as_ref(),
            );
        }
        let label = LAYER_PASS_LABELS[pass.segments.min(LAYER_PASS_LABELS.len() - 1)];
        pass.segments += 1;
        self.renderer
            .encode_pass(
                (self.recorder, &mut self.scratch.pass),
                target,
                (segments.as_slice(), SegmentLayout::Stacked),
                load_op,
                label,
            )
            .map(drop)
    }

    // The load op a pass into `page` starts with, and the fill it draws
    // first: a clear takes the whole texture, so a page drawn in a window
    // is cleared by filling the window with the clear colour.
    fn window_base(
        &mut self,
        page: &Page,
        load_op: wgpu::LoadOp<wgpu::Color>,
    ) -> (wgpu::LoadOp<wgpu::Color>, Option<ResolvedComposite>) {
        match (&page.window, load_op) {
            (Some(_), wgpu::LoadOp::Clear(color)) => (
                wgpu::LoadOp::Load,
                Some(self.window_fill(color, page.window().bounds)),
            ),
            _ => (load_op, None),
        }
    }

    fn window_fill(&mut self, color: wgpu::Color, window: DeviceRect) -> ResolvedComposite {
        let source = self.renderer.window_fill_source(self.recorder, color);
        direct_page::window_fill_composite(source, window)
    }

    // Clears the pass to the flush's first op when it is a solid fill of
    // the whole page, or else replays that opaque op from the layer cache
    // or admits it there, when nothing composited or drawn in place lies
    // beneath it.
    // Draws the prefix `ops` into the page, and the pixels it drew.
    fn encode_prefix(
        &mut self,
        pass: &LayerPass<'_>,
        ops: &[DrawOp],
        (base, records): (wgpu::LoadOp<wgpu::Color>, u32),
    ) -> Result<RetainedPixels, String> {
        let segment = PassSegment {
            scene: pass.layer,
            ops,
            composites: &[],
            offset: pass.page.offset,
            scissor: None,
            first_run_window: Some(FirstRun::Window(0..records)),
            transform: SegmentTransform::IDENTITY,
            scale: pass.scale,
        };
        let mark = self.renderer.stand_in_mark();
        self.renderer.encode_pass(
            (self.recorder, &mut self.scratch.pass),
            pass.page.pass_target(),
            (std::slice::from_ref(&segment), SegmentLayout::Stacked),
            base,
            "Layer Pass Prefix",
        )?;
        Ok(self.retained_pixels_since(mark))
    }

    #[inline(never)]
    fn reuse_opaque_prefix(
        &mut self,
        pass: &mut LayerPass<'_>,
        ops: &[DrawOp],
        base: wgpu::LoadOp<wgpu::Color>,
        composites: &mut Vec<ResolvedComposite>,
        load_op: &mut Option<wgpu::LoadOp<wgpu::Color>>,
        first_in_place_z: usize,
    ) -> Result<Option<FirstRun>, String> {
        if cranpose_core::DIAGNOSTICS.no_fill_cache.flag() {
            return Ok(None);
        }
        let context = page_context(pass, base);
        if let Some(fill) = page_fill_clear(&context, ops, composites, first_in_place_z) {
            // A windowed page keeps outside pixels; snap record 0 to the clear colour.
            if pass.page.window.is_some() {
                *load_op = Some(wgpu::LoadOp::Load);
                return Ok(fill.snapped_if_changed.map(FirstRun::SnappedPageFill));
            }
            *load_op = Some(wgpu::LoadOp::Clear(fill.clear));
            return Ok(Some(FirstRun::Window(1..u32::MAX)));
        }
        match opaque_prefix(&context, ops)
            .filter(|prefix| !drawn_beneath(prefix.z_index, composites, first_in_place_z))
        {
            Some(prefix) => {
                self.keep_opaque_prefix(pass, &ops[..1], (&prefix, base), composites, load_op)
            }
            None => Ok(None),
        }
    }

    // Replays `prefix`, the op `op` draws over `base`, from the layer cache,
    // or draws it into the page and keeps it there. Out of line: most pages
    // start with a clear.
    #[inline(never)]
    fn keep_opaque_prefix(
        &mut self,
        pass: &mut LayerPass<'_>,
        op: &[DrawOp],
        (prefix, base): (&OpaquePrefix, wgpu::LoadOp<wgpu::Color>),
        composites: &mut Vec<ResolvedComposite>,
        load_op: &mut Option<wgpu::LoadOp<wgpu::Color>>,
    ) -> Result<Option<FirstRun>, String> {
        let page_size = (pass.page.texture.width, pass.page.texture.height);
        let (x, y, width, height) = prefix.device_rect;
        let (pw, ph) = (width as u32, height as u32);
        if let Some(retained) = self.renderer.cached_layer(&prefix.key) {
            let texture = Rc::clone(&retained.texture);
            self.renderer
                .frame_stats
                .record_layer_cache_hit(&prefix.key, pw, ph);
            if let Some(gate) = self.renderer.gates.fills.get_mut(&prefix.command) {
                gate.hit(prefix.key);
            }
            composites.insert(0, prefix_blit(prefix, texture));
            return Ok(Some(FirstRun::Window(prefix.records..u32::MAX)));
        }
        // A frame that draws a window of the page draws only that part of
        // the prefix, which leaves nothing whole to keep.
        if pass.page.window.is_some() {
            return Ok(None);
        }
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&prefix.key, pw, ph);
        let admits = match self.renderer.gates.fills.entry(prefix.command) {
            Entry::Occupied(mut gate) => {
                if let Some(dead) = gate.get_mut().observe(prefix.key) {
                    self.renderer
                        .frame_txn
                        .stage_layer_remove(dead, LayerRemoval::Pool);
                }
                gate.get().admits()
            }
            Entry::Vacant(slot) => slot.insert(AdmissionGate::copied(prefix.key)).admits(),
        };
        let pixels = u64::from(pw) * u64::from(ph);
        let budget = u64::from(page_size.0) * u64::from(page_size.1);
        if !admits
            || self.prefix_admitted_pixels + pixels > budget
            || !self.renderer.layer_cache.fits(pw, ph)
        {
            return Ok(None);
        }
        let held = self.encode_prefix(pass, op, (base, prefix.records))?;
        let texture = Rc::new(self.renderer.acquire_retained_surface(pw, ph));
        let copy = pass
            .page
            .copy(
                DeviceRect::from_tuple((x, y, width, height)),
                &texture,
                [0.0, 0.0],
            )
            .ok_or_else(|| "an opaque prefix off the page's texel grid".to_string())?;
        self.recorder.copy_texture_region(copy);
        self.prefix_admitted_pixels += pixels;
        if self
            .renderer
            .stage_layer_insert(prefix.key, Retained::surface(texture, held), None)
        {
            self.renderer.frame_stats.record_prefix_admission();
            self.renderer.frame_txn.stage_fill_admission(prefix.command);
        }
        *load_op = Some(wgpu::LoadOp::Load);
        Ok(Some(FirstRun::Window(prefix.records..u32::MAX)))
    }
}
