//! Per-node retained GPU glyph spans for long multi-line paragraphs that
//! change from frame to frame (such as edited paragraphs or streaming chat
//! messages). Unchanged lines draw straight from their retained `GlyphRunArena`
//! spans with zero CPU glyph walks and zero per-frame GPU uploads; only lines
//! whose glyphs changed emit shared quads.

use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    ops::Range,
    rc::Rc,
};

use cranpose_core::{NodeId, hash::default as default_hash};
use cranpose_render_common::{
    glyph_mask::GlyphMaskCache, glyph_reach::InkSpread, text_atlas::draw_solid_text_lines,
};
use cranpose_text::TextLayout;
use cranpose_ui_graphics::{Rect, whole};

use super::{
    FrameUploads, GlyphDrawCmd, GlyphExtent, GlyphInstance, GlyphInstances, GlyphQuads,
    GlyphRunBounds, PassDepth, TEXT_GLYPH_GPU_RUN_IDLE_FRAMES, TargetRect, ViewportUniformParams,
    glyph_atlas::TextGlyphAtlas,
    glyph_instance::AtlasTexels,
    glyph_writer::GlyphWriter,
    text_glyph_cache::{
        CachedGpuTextGlyphRun, GlyphCmdSink, PreparedScissor, SharedGlyphScissor,
        TextGlyphRunCacheKey, record_shared_glyph_cmd,
    },
    text_item_cache::MAX_INDEXED_NODE_ID,
    text_resources::TextResources,
};
use crate::{glyph_run_arena::GlyphRunArena, gpu_stats::FrameStats, scene::TextDraw};

const MAX_RETAINED_PARAGRAPHS: usize = 8;
const PROBE_SLOTS: usize = 256;
const EMPTY_PROBE_NODE: u32 = u32::MAX;
const MISMATCH_COOLDOWN_INITIAL: u16 = 32;
const MISMATCH_COOLDOWN_MAX: u16 = 256;

struct RetainedParagraph {
    node_id: NodeId,
    paint_hash: u64,
    atlas_generation: u64,
    last_frame: u64,
    matched_once: bool,
    run: Rc<CachedGpuTextGlyphRun>,
    quad_ends: Vec<u32>,
    layout: TextLayout,
}

#[derive(Clone, Copy)]
struct ParagraphProbe {
    node_id: u32,
    paint_hash: u64,
    first_hash: u32,
    mid_hash: u32,
    last_hash: u32,
    cooldown_until: u32,
    cooldown_span: u16,
    has_sample: u8,
}

const EMPTY_PROBE: ParagraphProbe = ParagraphProbe {
    node_id: EMPTY_PROBE_NODE,
    paint_hash: 0,
    first_hash: 0,
    mid_hash: 0,
    last_hash: 0,
    cooldown_until: 0,
    cooldown_span: 0,
    has_sample: 0,
};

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
    pub(super) frame: u64,
}

#[derive(Clone, Copy)]
pub(super) struct ParagraphDrawInput<'a> {
    pub(super) text_draw: &'a TextDraw,
    pub(super) raster_rect: Rect,
    pub(super) reach: Rect,
    pub(super) text_scale: f32,
    pub(super) scissor: PreparedScissor,
    pub(super) viewport: ViewportUniformParams,
    pub(super) depth: PassDepth,
    pub(super) root_scale: f32,
}

pub(super) enum GlyphLineWrite {
    Ok(GlyphRunBounds),
    AtlasFull,
    Unsupported,
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn write_glyph_lines_once(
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
        atlas_texels: AtlasTexels::of_atlas(atlas.size()),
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
    let (bounds, written) = (writer.bounds, writer.quads.len() - start);
    stats.record_text_glyph_run_collected();
    stats.record_text_glyph_atlas_hits(u32::try_from(written).unwrap_or(u32::MAX));
    GlyphLineWrite::Ok(bounds)
}

pub(super) enum ParagraphEmitOutcome {
    Emitted,
    Fallback,
    AtlasFull,
}

pub(super) struct ParagraphGlyphCache {
    entries: [Option<RetainedParagraph>; MAX_RETAINED_PARAGRAPHS],
    probes: Vec<ParagraphProbe>,
    matches: Vec<u8>,
}

#[cold]
#[inline(never)]
pub(super) fn emit_changing_paragraph(
    text: &mut TextResources,
    key: TextGlyphRunCacheKey,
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
            frame: text.glyph_run_frame,
        };
        match text
            .paragraph_cache
            .try_emit(input, &mut stage, glyph_instances, glyph_cmds, upload)
        {
            ParagraphEmitOutcome::Emitted => {
                text.drawn_glyph_runs.put(key.0);
                return true;
            }
            ParagraphEmitOutcome::Fallback => return false,
            ParagraphEmitOutcome::AtlasFull => {
                if !text.empty_full_atlas(key, &mut emptied_largest, upload) {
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
            probes: Vec::new(),
            matches: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        for slot in &mut self.entries {
            *slot = None;
        }
    }

    fn in_cooldown(&self, id32: u32, frame32: u32) -> bool {
        self.probes
            .get(probe_slot(id32))
            .is_some_and(|p| p.node_id == id32 && frame32 < p.cooldown_until)
    }

    fn clear_cooldown(&mut self, id32: u32) {
        if let Some(p) = self.probes.get_mut(probe_slot(id32))
            && p.node_id == id32
        {
            p.cooldown_until = 0;
            p.cooldown_span = 0;
        }
    }

    fn probe_admits(&mut self, id32: u32, paint_hash: u64, text_draw: &TextDraw) -> bool {
        if self.probes.is_empty() {
            self.probes.resize(PROBE_SLOTS, EMPTY_PROBE);
        }
        let slot = probe_slot(id32);
        let prev = self.probes[slot];
        if prev.node_id != id32 {
            let sample = sample_line_hashes(text_draw);
            self.probes[slot] = ParagraphProbe {
                node_id: id32,
                paint_hash,
                first_hash: sample[0],
                mid_hash: sample[1],
                last_hash: sample[2],
                cooldown_until: 0,
                cooldown_span: 0,
                has_sample: 1,
            };
            return false;
        }
        if prev.paint_hash != paint_hash {
            self.probes[slot].paint_hash = paint_hash;
            self.probes[slot].has_sample = 0;
            return false;
        }
        let sample = sample_line_hashes(text_draw);
        let admitted = if prev.has_sample != 0 {
            let hits = u8::from(sample[0] == prev.first_hash)
                + u8::from(sample[1] == prev.mid_hash)
                + u8::from(sample[2] == prev.last_hash);
            let need = if text_draw.layout.line_count() <= 2 {
                1
            } else {
                2
            };
            hits >= need
        } else {
            false
        };
        let p = &mut self.probes[slot];
        p.first_hash = sample[0];
        p.mid_hash = sample[1];
        p.last_hash = sample[2];
        p.has_sample = 1;
        admitted
    }

    fn record_mismatch_cooldown(&mut self, id32: u32, frame32: u32) {
        if self.probes.is_empty() {
            self.probes.resize(PROBE_SLOTS, EMPTY_PROBE);
        }
        let slot = probe_slot(id32);
        let prev_span = if self.probes[slot].node_id == id32 {
            self.probes[slot].cooldown_span
        } else {
            0
        };
        let span = if prev_span == 0 {
            MISMATCH_COOLDOWN_INITIAL
        } else {
            prev_span.saturating_mul(2).min(MISMATCH_COOLDOWN_MAX)
        };
        self.probes[slot] = ParagraphProbe {
            node_id: id32,
            paint_hash: 0,
            first_hash: 0,
            mid_hash: 0,
            last_hash: 0,
            cooldown_until: frame32.saturating_add(u32::from(span)),
            cooldown_span: span,
            has_sample: 0,
        };
    }

    pub(super) fn begin_frame(&mut self, frame: u64, atlas_generation: u64, evacuating: &[u64]) {
        for slot in &mut self.entries {
            if let Some(entry) = slot.as_ref()
                && (entry.atlas_generation != atlas_generation
                    || frame.saturating_sub(entry.last_frame) > TEXT_GLYPH_GPU_RUN_IDLE_FRAMES
                    || evacuating.contains(&entry.run.span.chunk()))
            {
                *slot = None;
            }
        }
    }

    pub(super) fn try_emit(
        &mut self,
        input: ParagraphDrawInput<'_>,
        stage: &mut GlyphStage<'_>,
        glyph_instances: &mut GlyphInstances,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> ParagraphEmitOutcome {
        let text_draw = input.text_draw;
        let node_id = text_draw.node_id;
        if !text_draw.string().span_styles().is_empty() || node_id.0 >= MAX_INDEXED_NODE_ID {
            return ParagraphEmitOutcome::Fallback;
        }
        let id32 = u32::try_from(node_id.0).unwrap_or(EMPTY_PROBE_NODE);
        let frame32 = u32::try_from(stage.frame).unwrap_or(u32::MAX);
        if self.in_cooldown(id32, frame32) {
            return ParagraphEmitOutcome::Fallback;
        }
        let origin = [input.raster_rect.x, input.raster_rect.y];
        let Some(kind) = upload
            .pipelines
            .retained_glyph_quads(input.depth, input.viewport, origin)
        else {
            return ParagraphEmitOutcome::Fallback;
        };
        let Some(scissor) =
            input
                .scissor
                .resolve(text_draw, input.reach, input.viewport, input.root_scale)
        else {
            return ParagraphEmitOutcome::Emitted;
        };
        let mut idx = None;
        for (i, slot) in self.entries.iter().enumerate() {
            if let Some(entry) = slot.as_ref()
                && entry.node_id == node_id
            {
                idx = Some(i);
                break;
            }
        }
        let paint_hash =
            paragraph_paint_hash(text_draw, input.text_scale, stage.atlas.generation());
        if idx.is_none() && !self.probe_admits(id32, paint_hash, text_draw) {
            return ParagraphEmitOutcome::Fallback;
        }
        let text = (text_draw, input.raster_rect, input.text_scale);
        let draw = (kind, scissor, input.viewport);
        if let Some(i) = idx {
            let (same_paint, ever_matched) = match self.entries[i].as_mut() {
                Some(entry) => {
                    entry.last_frame = stage.frame;
                    (entry.paint_hash == paint_hash, entry.matched_once)
                }
                None => (false, true),
            };
            if same_paint {
                let (matched, suffix) = self.match_lines(i, text_draw, input.text_scale);
                if matched > 0 && matched * 2 >= text_draw.layout.line_count() {
                    if let Some(entry) = self.entries[i].as_mut() {
                        entry.matched_once = true;
                    }
                    self.clear_cooldown(id32);
                    return self.emit_matched_plan(
                        (i, suffix),
                        text,
                        draw,
                        stage,
                        (glyph_instances, glyph_cmds),
                        upload,
                    );
                }
            }
            if !ever_matched {
                self.entries[i] = None;
                self.record_mismatch_cooldown(id32, frame32);
                return ParagraphEmitOutcome::Fallback;
            }
        }
        self.replace_entry((idx, paint_hash), text, draw, stage, glyph_cmds, upload)
    }

    fn replace_entry(
        &mut self,
        (idx, paint_hash): (Option<usize>, u64),
        text: (&TextDraw, Rect, f32),
        draw: (GlyphQuads, TargetRect, ViewportUniformParams),
        stage: &mut GlyphStage<'_>,
        glyph_cmds: &mut GlyphCmdSink<'_>,
        upload: &mut FrameUploads<'_>,
    ) -> ParagraphEmitOutcome {
        let slot = match idx {
            Some(i) => i,
            None => match pick_eviction_slot(&self.entries, stage.frame) {
                Some(i) => i,
                None => return ParagraphEmitOutcome::Fallback,
            },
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
            GlyphLineWrite::Ok(_) => {}
            GlyphLineWrite::AtlasFull => return ParagraphEmitOutcome::AtlasFull,
            GlyphLineWrite::Unsupported => {
                if let Some(i) = idx {
                    self.entries[i] = None;
                }
                return ParagraphEmitOutcome::Fallback;
            }
        }
        let Some(span) = stage
            .arena
            .place_staged(&upload.pipelines.device, staged_start)
        else {
            if let Some(i) = idx {
                self.entries[i] = None;
            }
            return ParagraphEmitOutcome::Fallback;
        };
        let atlas_generation = stage.atlas.generation();
        let entry = RetainedParagraph {
            node_id: text_draw.node_id,
            paint_hash,
            atlas_generation,
            last_frame: stage.frame,
            matched_once: false,
            run: Rc::new(CachedGpuTextGlyphRun {
                span,
                atlas_generation,
                last_frame: Cell::new(stage.frame),
            }),
            quad_ends,
            layout: text_draw.layout.clone(),
        };
        let vis = vis_y_bounds(draw.1, draw.2.offset[1], raster_rect.y);
        let can_cull = text_draw.layout.glyphs_stay_within_lines()
            && text_draw.spread() == InkSpread::default();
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
        self.entries[slot] = Some(entry);
        ParagraphEmitOutcome::Emitted
    }

    fn match_lines(
        &mut self,
        idx: usize,
        text_draw: &TextDraw,
        text_scale: f32,
    ) -> (usize, Option<ShiftedSuffix>) {
        let new_layout = &text_draw.layout;
        let line_count = new_layout.line_count();
        self.matches.clear();
        self.matches.resize(line_count, 0);
        let Some(entry) = self.entries[idx].as_ref() else {
            return (0, None);
        };
        let old_count = entry.quad_ends.len();
        let mut matched = 0usize;
        let limit = old_count.min(line_count);
        for (line_idx, matched_flag) in self.matches[..limit].iter_mut().enumerate() {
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
                if self.matches[new_i] != 0 {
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
        &mut self,
        (idx, suffix): (usize, Option<ShiftedSuffix>),
        (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
        (kind, scissor, viewport): (GlyphQuads, TargetRect, ViewportUniformParams),
        stage: &mut GlyphStage<'_>,
        (glyph_instances, glyph_cmds): (&mut GlyphInstances, &mut GlyphCmdSink<'_>),
        upload: &mut FrameUploads<'_>,
    ) -> ParagraphEmitOutcome {
        let Some(entry) = self.entries[idx].as_ref() else {
            return ParagraphEmitOutcome::Fallback;
        };
        let cmds_start = glyph_cmds.cmds.len();
        let plain_start = glyph_instances.plain.len();
        let mut local_sink = GlyphCmdSink::new(glyph_cmds.cmds);
        let vis = vis_y_bounds(scissor, viewport.offset[1], raster_rect.y);
        let can_cull = text_draw.layout.glyphs_stay_within_lines()
            && text_draw.spread() == InkSpread::default();
        entry.run.last_frame.set(stage.frame);
        let count = match suffix {
            Some(s) => s.new_start,
            None => self.matches.len(),
        };
        let mut i = 0;
        while i < count {
            let kept = self.matches[i];
            let mut j = i + 1;
            while j < count && self.matches[j] == kept {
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
                let visible = if can_cull {
                    visible_lines(&text_draw.layout, i..j, text_scale, vis)
                } else {
                    i..j
                };
                if !visible.is_empty() {
                    let outcome = emit_changed_lines(
                        (text_draw, raster_rect, text_scale),
                        visible,
                        (scissor, viewport),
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
            let len = self.matches.len() - s.new_start;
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
}

fn emit_changed_lines(
    (text_draw, raster_rect, text_scale): (&TextDraw, Rect, f32),
    lines: Range<usize>,
    (scissor, viewport): (TargetRect, ViewportUniformParams),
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
        GlyphLineWrite::Ok(bounds) => {
            let end = glyph_instances.plain.len();
            if end > start {
                let mut extent = GlyphExtent::EMPTY;
                extent.add(bounds.at(origin));
                let shared_kind = GlyphQuads::plain_at(
                    [origin[0], origin[1], origin[0], origin[1]],
                    viewport.offset,
                );
                record_shared_glyph_cmd(
                    stage.atlas,
                    (start..end, shared_kind),
                    (SharedGlyphScissor::Clipped(extent, scissor), viewport),
                    sink,
                );
            }
            ParagraphEmitOutcome::Emitted
        }
        GlyphLineWrite::AtlasFull => ParagraphEmitOutcome::AtlasFull,
        GlyphLineWrite::Unsupported => ParagraphEmitOutcome::Fallback,
    }
}

fn probe_slot(id32: u32) -> usize {
    let top = u64::from(id32)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .to_be_bytes()[0];
    usize::from(top)
}

fn line_fingerprint(layout: &TextLayout, text: &str, line: usize) -> u32 {
    let mut state = default_hash::new();
    layout.line_left(line).to_bits().hash(&mut state);
    layout.line_right(line).to_bits().hash(&mut state);
    let start = layout.line_start(line);
    let end = layout.line_end(line);
    if let Some(slice) = text.get(start..end) {
        slice.hash(&mut state);
    }
    let bytes = state.finish().to_le_bytes();
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn sample_line_hashes(text_draw: &TextDraw) -> [u32; 3] {
    let layout = &text_draw.layout;
    let count = layout.line_count();
    if count == 0 {
        return [0; 3];
    }
    let text = text_draw.string().text();
    [
        line_fingerprint(layout, text, 0),
        line_fingerprint(layout, text, count / 2),
        line_fingerprint(layout, text, count - 1),
    ]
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
        if entry.last_frame < oldest_frame {
            oldest_frame = entry.last_frame;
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

fn visible_lines(
    layout: &TextLayout,
    range: Range<usize>,
    text_scale: f32,
    (vis_top, vis_bot): (f32, f32),
) -> Range<usize> {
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

fn emit_retained_line_run(
    entry: &RetainedParagraph,
    lines: Range<usize>,
    dy_px: i32,
    (raster_rect, text_scale, vis, can_cull): (Rect, f32, (f32, f32), bool),
    (kind, scissor, viewport): (GlyphQuads, TargetRect, ViewportUniformParams),
    atlas: &TextGlyphAtlas,
    sink: &mut GlyphCmdSink<'_>,
) {
    let visible = if can_cull {
        visible_lines(
            &entry.layout,
            lines,
            text_scale,
            (vis.0 - dy_px as f32, vis.1 - dy_px as f32),
        )
    } else {
        lines
    };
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
    sink.cmds.push(GlyphDrawCmd::retained_range(
        (
            Rc::clone(&entry.run),
            (span_start + q_start)..(span_start + q_end),
            TextResources::retained_glyph_viewport(viewport, shifted_rect),
            kind == GlyphQuads::Aligned,
        ),
        scissor,
        atlas.bind_group(viewport.transform),
    ));
}
