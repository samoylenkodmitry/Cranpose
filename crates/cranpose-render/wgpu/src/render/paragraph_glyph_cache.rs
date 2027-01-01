//! Per-node retained GPU glyph spans for long multi-line paragraphs that
//! change from frame to frame (such as edited paragraphs or streaming chat
//! messages). Unchanged lines draw straight from their retained `GlyphRunArena`
//! spans with zero CPU glyph walks and zero per-frame GPU uploads; only lines
//! whose glyphs changed emit shared quads.

use std::{
    hash::{Hash, Hasher},
    ops::Range,
    rc::Rc,
};

use cranpose_core::{
    NodeId, collections::recent_hashes::RecentHashes, hash::default as default_hash,
};
use cranpose_render_common::{
    glyph_mask::GlyphMaskCache, glyph_reach::InkSpread, text_atlas::draw_solid_text_lines,
};
use cranpose_text::TextLayout;
use cranpose_ui_graphics::{Rect, whole};

use super::{
    FrameUploads, GlyphDrawCmd, GlyphInstance, GlyphInstances, GlyphQuads, GlyphRunBounds,
    TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, TargetRect, ViewportUniformParams,
    glyph_atlas::TextGlyphAtlas,
    glyph_writer::GlyphWriter,
    text_glyph_cache::{
        CachedGpuTextGlyphRun, GlyphCmdSink, PreparedScissor, TextGlyphRunCacheKey,
        push_shared_glyph_cmd,
    },
    text_item_cache::MAX_INDEXED_NODE_ID,
    text_resources::TextResources,
};
use crate::{glyph_run_arena::GlyphRunArena, gpu_stats::FrameStats, scene::TextDraw};

const MAX_RETAINED_PARAGRAPHS: usize = 8;
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;

struct RetainedParagraph {
    node_id: NodeId,
    paint_hash: u64,
    last_key: TextGlyphRunCacheKey,
    matched_once: bool,
    run: Rc<CachedGpuTextGlyphRun>,
    quad_ends: Vec<u32>,
    layout: TextLayout,
}

#[derive(Clone, Copy)]
struct ShiftedSuffix {
    new_start: usize,
    old_start: usize,
    dy_px: i32,
}

pub(super) struct GlyphStage<'a> {
    pub(super) atlas: &'a mut TextGlyphAtlas,
    pub(super) masks: &'a mut GlyphMaskCache,
    pub(super) arena: &'a mut GlyphRunArena,
    pub(super) seen: &'a mut RecentHashes<4>,
    pub(super) frame: u64,
}

#[derive(Clone, Copy)]
pub(super) struct ParagraphDrawInput<'a> {
    pub(super) key: TextGlyphRunCacheKey,
    pub(super) slot: Option<usize>,
    pub(super) text_draw: &'a TextDraw,
    pub(super) raster_rect: Rect,
    pub(super) reach: Rect,
    pub(super) text_scale: f32,
    pub(super) scissor: PreparedScissor,
    pub(super) viewport: ViewportUniformParams,
    pub(super) kind: GlyphQuads,
    pub(super) root_scale: f32,
}

enum GlyphLineWrite {
    Ok,
    AtlasFull,
    Unsupported,
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn write_glyph_lines_once(
    (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
    lines: Range<usize>,
    origin: [f32; 2],
    quads: &mut Vec<GlyphInstance>,
    mut quad_ends: Option<&mut Vec<u32>>,
    (atlas, masks, stats): (&mut TextGlyphAtlas, &mut GlyphMaskCache, &mut FrameStats),
) -> GlyphLineWrite {
    let start = quads.len();
    let hinting = masks.static_hinting();
    let mut writer = GlyphWriter {
        atlas,
        masks,
        stats,
        quads,
        origin,
        bounds: GlyphRunBounds::EMPTY,
        full: false,
    };
    let request = text_draw.raster_request(raster_rect, text_scale);
    let mut line = lines.start;
    while line < lines.end {
        let next = if quad_ends.is_some() {
            line + 1
        } else {
            lines.end
        };
        if !draw_solid_text_lines(request, hinting, line..next, &mut writer) {
            writer.quads.truncate(start);
            return GlyphLineWrite::Unsupported;
        }
        if writer.full {
            writer.quads.truncate(start);
            return GlyphLineWrite::AtlasFull;
        }
        if let Some(ends) = quad_ends.as_deref_mut() {
            ends.push(u32::try_from(writer.quads.len() - start).unwrap_or(u32::MAX));
        }
        line = next;
    }
    let written = writer.quads.len() - start;
    stats.record_text_glyph_run_collected();
    stats.record_text_glyph_atlas_hits(u32::try_from(written).unwrap_or(u32::MAX));
    GlyphLineWrite::Ok
}

pub(super) enum ParagraphEmitOutcome {
    Emitted,
    Fallback,
    AtlasFull,
}

pub(super) struct ParagraphGlyphCache {
    entries: [Option<RetainedParagraph>; MAX_RETAINED_PARAGRAPHS],
    active: u8,
    matches: Vec<u8>,
}

#[cold]
#[inline(never)]
pub(super) fn emit_changing_paragraph(
    text: &mut TextResources,
    input: ParagraphDrawInput<'_>,
    glyph_instances: &mut GlyphInstances,
    glyph_cmds: &mut GlyphCmdSink<'_>,
    upload: &mut FrameUploads<'_>,
) -> bool {
    let mut emptied_largest = false;
    for _ in 0..2 {
        let mut stage = GlyphStage {
            atlas: &mut text.glyph_atlas,
            masks: &mut text.glyph_mask_cache,
            arena: &mut text.glyph_run_arena,
            seen: &mut text.drawn_glyph_runs,
            frame: text.glyph_run_frame,
        };
        match text
            .paragraph_cache
            .try_emit(input, &mut stage, glyph_instances, glyph_cmds, upload)
        {
            ParagraphEmitOutcome::Emitted => return true,
            ParagraphEmitOutcome::Fallback => return false,
            ParagraphEmitOutcome::AtlasFull => {
                if !text.empty_full_atlas(input.key, &mut emptied_largest, upload) {
                    return false;
                }
            }
        }
    }
    false
}

impl ParagraphGlyphCache {
    pub(super) fn new() -> Self {
        const EMPTY: Option<RetainedParagraph> = None;
        Self {
            entries: [EMPTY; MAX_RETAINED_PARAGRAPHS],
            active: 0,
            matches: Vec::new(),
        }
    }

    fn clear_slot(&mut self, idx: usize) {
        if self.entries[idx].take().is_some() {
            self.active -= 1;
        }
    }

    fn set_slot(&mut self, idx: usize, entry: RetainedParagraph) {
        if self.entries[idx].replace(entry).is_none() {
            self.active += 1;
        }
    }

    pub(super) fn clear(&mut self) {
        if self.active == 0 {
            return;
        }
        for slot in &mut self.entries {
            *slot = None;
        }
        self.active = 0;
    }

    pub(super) fn begin_frame(&mut self, frame: u64, atlas_generation: u64, evacuating: &[u64]) {
        if self.active == 0 {
            return;
        }
        for slot in &mut self.entries {
            if let Some(entry) = slot.as_ref()
                && (entry.run.atlas_generation != atlas_generation
                    || frame.saturating_sub(entry.run.last_frame.get())
                        > TEXT_GLYPH_GPU_RUN_IDLE_FRAMES
                    || evacuating.contains(&entry.run.span.chunk()))
            {
                *slot = None;
                self.active -= 1;
            }
        }
    }

    // A return to an earlier edit can still reuse the unchanged lines. Only
    // consecutive draws of the same version justify a second, complete run.
    pub(super) fn previous(&self, node_id: NodeId) -> Option<(usize, TextGlyphRunCacheKey)> {
        if self.active == 0 {
            return None;
        }
        self.entries.iter().enumerate().find_map(|(slot, entry)| {
            let entry = entry.as_ref()?;
            (entry.node_id == node_id).then_some((slot, entry.last_key))
        })
    }

    fn try_emit(
        &mut self,
        input: ParagraphDrawInput<'_>,
        stage: &mut GlyphStage<'_>,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> ParagraphEmitOutcome {
        let text_draw = input.text_draw;
        let node_id = text_draw.node_id;
        if node_id.0 >= MAX_INDEXED_NODE_ID
            || seen_contains(stage.seen, cooldown_tag(node_id, stage.frame >> 5))
        {
            return ParagraphEmitOutcome::Fallback;
        }
        let Some(scissor) =
            input
                .scissor
                .resolve(text_draw, input.reach, &input.viewport, input.root_scale)
        else {
            return ParagraphEmitOutcome::Emitted;
        };
        // Resetting the atlas before a retry clears all the slots.
        let idx = input.slot.filter(|_| self.active > 0);
        let paint_hash =
            paragraph_paint_hash(text_draw, input.text_scale, stage.atlas.generation());
        if idx.is_none()
            && !probe_admits(
                stage.seen,
                node_id,
                paint_hash,
                &text_draw.layout,
                stage.frame,
            )
        {
            return ParagraphEmitOutcome::Fallback;
        }
        let text = (text_draw, input.raster_rect, input.text_scale);
        let draw = (input.kind, scissor, input.viewport);
        if let Some(i) = idx
            && let Some(entry) = self.entries[i].as_mut()
        {
            entry.run.last_frame.set(stage.frame);
            if entry.paint_hash == paint_hash {
                let (matched, suffix) =
                    match_lines(entry, &mut self.matches, text_draw, input.text_scale);
                if matched > 0 && matched * 2 >= text_draw.layout.line_count() {
                    entry.matched_once = true;
                    entry.last_key = input.key;
                    return emit_matched_plan(
                        (entry, &self.matches, suffix),
                        text,
                        draw,
                        stage,
                        (glyph_instances, glyph_cmds),
                        upload,
                    );
                }
            }
            if !entry.matched_once {
                self.clear_slot(i);
                let epoch = stage.frame >> 5;
                seen_put(stage.seen, cooldown_tag(node_id, epoch));
                seen_put(stage.seen, cooldown_tag(node_id, epoch.wrapping_add(1)));
                return ParagraphEmitOutcome::Fallback;
            }
        }
        self.replace_entry(
            (idx, paint_hash, input.key),
            text,
            draw,
            stage,
            glyph_cmds,
            upload,
        )
    }

    fn replace_entry(
        &mut self,
        (idx, paint_hash, key): (Option<usize>, u64, TextGlyphRunCacheKey),
        text: (&TextDraw, Rect, f32),
        draw: (GlyphQuads, TargetRect, ViewportUniformParams),
        stage: &mut GlyphStage<'_>,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> ParagraphEmitOutcome {
        let Some(slot) = idx.or_else(|| pick_eviction_slot(&self.entries, stage.frame)) else {
            return ParagraphEmitOutcome::Fallback;
        };
        let (text_draw, raster_rect, text_scale) = text;
        let lines = 0..text_draw.layout.line_count();
        let mut quad_ends = Vec::with_capacity(lines.len());
        let staged = stage.arena.staged();
        let staged_start = staged.len();
        match write_glyph_lines_once(
            text,
            lines,
            [0.0, 0.0],
            staged,
            Some(&mut quad_ends),
            (stage.atlas, stage.masks, upload.stats),
        ) {
            GlyphLineWrite::Ok => {}
            GlyphLineWrite::AtlasFull => return ParagraphEmitOutcome::AtlasFull,
            GlyphLineWrite::Unsupported => {
                if let Some(i) = idx {
                    self.clear_slot(i);
                }
                return ParagraphEmitOutcome::Fallback;
            }
        }
        let atlas_generation = stage.atlas.generation();
        let Some(run) = TextResources::place_retained_run(
            stage.arena,
            &upload.pipelines.device,
            staged_start,
            atlas_generation,
            stage.frame,
        ) else {
            if let Some(i) = idx {
                self.clear_slot(i);
            }
            return ParagraphEmitOutcome::Fallback;
        };
        let entry = RetainedParagraph {
            node_id: text_draw.node_id,
            paint_hash,
            last_key: key,
            matched_once: false,
            run,
            quad_ends,
            layout: text_draw.layout.clone(),
        };
        let vis = vis_y_bounds(draw.1, draw.2.offset[1], raster_rect.y);
        let can_cull = can_cull_lines(text_draw);
        let mut local_sink = GlyphCmdSink::new(glyph_cmds.cmds);
        emit_retained_line_run(
            &entry,
            0..entry.quad_ends.len(),
            0,
            (raster_rect, text_scale, vis, can_cull),
            draw,
            stage.atlas,
            &mut local_sink,
        );
        self.set_slot(slot, entry);
        ParagraphEmitOutcome::Emitted
    }
}

fn match_lines(
    entry: &RetainedParagraph,
    matches: &mut Vec<u8>,
    text_draw: &TextDraw,
    text_scale: f32,
) -> (usize, Option<ShiftedSuffix>) {
    let new_layout = &text_draw.layout;
    let line_count = new_layout.line_count();
    matches.clear();
    matches.resize(line_count, 0);
    let old_count = entry.quad_ends.len();
    let mut matched = 0usize;
    let limit = old_count.min(line_count);
    for (line_idx, matched_flag) in matches[..limit].iter_mut().enumerate() {
        if new_layout.line_baseline(line_idx).to_bits()
            == entry.layout.line_baseline(line_idx).to_bits()
            && new_layout.line_matches_glyphs(line_idx, &entry.layout, line_idx)
        {
            *matched_flag = 1;
            matched += 1;
        }
    }
    let mut suffix: Option<ShiftedSuffix> = None;
    if line_count != old_count
        && text_draw.text_style.span_style.baseline_shift.is_none()
        && new_layout.glyphs_stay_within_lines()
        && entry.layout.glyphs_stay_within_lines()
    {
        let mut new_i = line_count;
        let mut old_i = old_count;
        while new_i > 0 && old_i > 0 {
            new_i -= 1;
            old_i -= 1;
            if matches[new_i] != 0 {
                break;
            }
            let dy_px = whole::round_to_i32(new_layout.line_baseline(new_i) * text_scale)
                - whole::round_to_i32(entry.layout.line_baseline(old_i) * text_scale);
            if let Some(prev) = suffix
                && prev.dy_px != dy_px
            {
                break;
            }
            if !new_layout.line_matches_glyphs(new_i, &entry.layout, old_i) {
                break;
            }
            suffix = Some(ShiftedSuffix {
                new_start: new_i,
                old_start: old_i,
                dy_px,
            });
            matched += 1;
        }
    }
    (matched, suffix)
}

fn emit_matched_plan(
    (entry, matches, suffix): (&RetainedParagraph, &[u8], Option<ShiftedSuffix>),
    (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
    (kind, scissor, viewport): (GlyphQuads, TargetRect, ViewportUniformParams),
    stage: &mut GlyphStage<'_>,
    (glyph_instances, glyph_cmds): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
    upload: &mut FrameUploads<'_>,
) -> ParagraphEmitOutcome {
    let cmds_start = glyph_cmds.cmds.len();
    let plain_start = glyph_instances.plain.len();
    let mut local_sink = GlyphCmdSink::new(glyph_cmds.cmds);
    let vis = vis_y_bounds(scissor, viewport.offset[1], raster_rect.y);
    let can_cull = can_cull_lines(text_draw);
    let count = suffix.map_or(matches.len(), |s| s.new_start);
    let mut i = 0;
    while i < count {
        let kept = matches[i];
        let mut j = i + 1;
        while j < count && matches[j] == kept {
            j += 1;
        }
        if kept != 0 {
            emit_retained_line_run(
                entry,
                i..j,
                0,
                (raster_rect, text_scale, vis, can_cull),
                (kind, scissor, viewport),
                stage.atlas,
                &mut local_sink,
            );
        } else {
            let visible = cull_lines(&text_draw.layout, i..j, text_scale, vis, can_cull);
            if !visible.is_empty() {
                let outcome = emit_changed_lines(
                    (text_draw, raster_rect, text_scale),
                    visible,
                    (kind, scissor, viewport),
                    stage,
                    (glyph_instances, &mut local_sink),
                    upload,
                );
                if !matches!(outcome, ParagraphEmitOutcome::Emitted) {
                    glyph_cmds.cmds.truncate(cmds_start);
                    glyph_instances.plain.truncate(plain_start);
                    return outcome;
                }
            }
        }
        i = j;
    }
    if let Some(s) = suffix {
        let len = matches.len() - s.new_start;
        emit_retained_line_run(
            entry,
            s.old_start..(s.old_start + len),
            s.dy_px,
            (raster_rect, text_scale, vis, can_cull),
            (kind, scissor, viewport),
            stage.atlas,
            &mut local_sink,
        );
    }
    ParagraphEmitOutcome::Emitted
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn seen_contains(seen: &RecentHashes<4>, tag: u64) -> bool {
    seen.contains(tag)
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn seen_put(seen: &mut RecentHashes<4>, tag: u64) {
    seen.put(tag);
}

fn probe_admits(
    seen: &mut RecentHashes<4>,
    node_id: NodeId,
    paint_hash: u64,
    layout: &TextLayout,
    frame: u64,
) -> bool {
    let count = layout.line_count();
    if count == 0 {
        return false;
    }
    let prev_tag = mix64(frame.wrapping_sub(1));
    let curr_tag = mix64(frame);
    let node_paint = mix64(node_id.0 as u64) ^ paint_hash.rotate_left(17);
    let lines = [0, count / 2, count - 1];
    let mut hits = 0u8;
    for (slot, line) in lines.into_iter().enumerate() {
        let base = node_paint ^ mix64(layout.line_fingerprint(line) ^ (slot as u64));
        if seen_contains(seen, base ^ prev_tag) {
            hits += 1;
        }
        seen_put(seen, base ^ curr_tag);
    }
    hits >= if count <= 2 { 1 } else { 2 }
}

fn can_cull_lines(text_draw: &TextDraw) -> bool {
    text_draw.layout.glyphs_stay_within_lines() && text_draw.spread() == InkSpread::default()
}

fn emit_changed_lines(
    (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
    lines: Range<usize>,
    (kind, scissor, viewport): (GlyphQuads, TargetRect, ViewportUniformParams),
    stage: &mut GlyphStage<'_>,
    (glyph_instances, sink): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
    upload: &mut FrameUploads<'_>,
) -> ParagraphEmitOutcome {
    let origin = [raster_rect.x, raster_rect.y];
    let start = glyph_instances.plain.len();
    match write_glyph_lines_once(
        (text_draw, raster_rect, text_scale),
        lines,
        origin,
        &mut glyph_instances.plain,
        None,
        (stage.atlas, stage.masks, upload.stats),
    ) {
        GlyphLineWrite::Ok => {
            let end = glyph_instances.plain.len();
            if end > start {
                push_shared_glyph_cmd(
                    stage.atlas,
                    (start..end, kind),
                    (Some(scissor), scissor),
                    &viewport.transform,
                    sink,
                );
            }
            ParagraphEmitOutcome::Emitted
        }
        GlyphLineWrite::AtlasFull => ParagraphEmitOutcome::AtlasFull,
        GlyphLineWrite::Unsupported => ParagraphEmitOutcome::Fallback,
    }
}

fn mix64(x: u64) -> u64 {
    let x = x.wrapping_mul(MIX);
    (x ^ (x >> 32)).wrapping_mul(MIX)
}

fn cooldown_tag(node_id: NodeId, epoch: u64) -> u64 {
    mix64((node_id.0 as u64) ^ 1) ^ mix64(epoch ^ 2)
}

fn paragraph_paint_hash(text_draw: &TextDraw, text_scale: f32, atlas_generation: u64) -> u64 {
    let mut state = default_hash::new();
    atlas_generation.hash(&mut state);
    text_draw.style_hash.hash(&mut state);
    text_draw.hash_glyph_paint(&mut state);
    text_draw.font_size.to_bits().hash(&mut state);
    text_scale.to_bits().hash(&mut state);
    state.finish()
}

fn pick_eviction_slot(
    entries: &[Option<RetainedParagraph>; MAX_RETAINED_PARAGRAPHS],
    frame: u64,
) -> Option<usize> {
    let mut oldest = 0;
    let mut oldest_frame = u64::MAX;
    for (i, slot) in entries.iter().enumerate() {
        let Some(entry) = slot.as_ref() else {
            return Some(i);
        };
        let last_frame = entry.run.last_frame.get();
        if last_frame < oldest_frame {
            oldest_frame = last_frame;
            oldest = i;
        }
    }
    (frame.saturating_sub(oldest_frame) > 1).then_some(oldest)
}

fn vis_y_bounds(scissor: TargetRect, offset_y: f32, origin_y: f32) -> (f32, f32) {
    (
        scissor.1 as f32 + offset_y - origin_y,
        (scissor.1 + scissor.3) as f32 + offset_y - origin_y,
    )
}

fn cull_lines(
    layout: &TextLayout,
    range: Range<usize>,
    text_scale: f32,
    (vis_top, vis_bot): (f32, f32),
    can_cull: bool,
) -> Range<usize> {
    if !can_cull {
        return range;
    }
    const PAD: f32 = 2.0;
    let mut start = range.start;
    while start < range.end && layout.line_bottom(start) * text_scale + PAD <= vis_top {
        start += 1;
    }
    let mut end = range.end;
    while end > start && layout.line_top(end - 1) * text_scale - PAD >= vis_bot {
        end -= 1;
    }
    start..end
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn emit_retained_line_run(
    entry: &RetainedParagraph,
    lines: Range<usize>,
    dy_px: i32,
    (raster_rect, text_scale, vis, can_cull): (Rect, f32, (f32, f32), bool),
    (kind, scissor, viewport): (GlyphQuads, TargetRect, ViewportUniformParams),
    atlas: &TextGlyphAtlas,
    sink: &mut GlyphCmdSink<'_>,
) {
    let visible = cull_lines(
        &entry.layout,
        lines,
        text_scale,
        (vis.0 - dy_px as f32, vis.1 - dy_px as f32),
        can_cull,
    );
    if visible.is_empty() {
        return;
    }
    let q_start = if visible.start == 0 {
        0
    } else {
        entry.quad_ends[visible.start - 1]
    };
    let q_end = entry.quad_ends[visible.end - 1];
    if q_start >= q_end {
        return;
    }
    let span_start = entry.run.span.instances().start;
    let shifted_rect = Rect {
        y: raster_rect.y + dy_px as f32,
        ..raster_rect
    };
    GlyphDrawCmd::push_retained(
        sink.cmds,
        (
            Rc::clone(&entry.run),
            (span_start + q_start)..(span_start + q_end),
            kind,
        ),
        (viewport, shifted_rect, scissor),
        atlas,
    );
}
