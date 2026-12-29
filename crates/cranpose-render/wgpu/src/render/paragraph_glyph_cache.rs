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

use cranpose_core::{
    NodeId, collections::recent_hashes::RecentHashes, hash::default as default_hash,
};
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
const SEEN_MULTILINE_SLOTS: usize = 256;

struct RetainedParagraph {
    node_id: NodeId,
    paint_hash: u64,
    atlas_generation: u64,
    last_frame: u64,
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

#[inline(never)]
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
    seen_multiline: RecentHashes<4>,
    entries: [Option<RetainedParagraph>; MAX_RETAINED_PARAGRAPHS],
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
        Self {
            seen_multiline: RecentHashes::new(SEEN_MULTILINE_SLOTS),
            entries: std::array::from_fn(|_| None),
            matches: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        for slot in &mut self.entries {
            *slot = None;
        }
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
        if !text_draw.string().span_styles().is_empty()
            || text_draw.node_id.0 >= MAX_INDEXED_NODE_ID
        {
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
        let node_id = text_draw.node_id;
        let idx = self
            .entries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|e| e.node_id == node_id));
        if idx.is_none() {
            let node_hash = (node_id.0 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            if !self.seen_multiline.contains(node_hash) {
                self.seen_multiline.put(node_hash);
                return ParagraphEmitOutcome::Fallback;
            }
        }
        let paint_hash =
            paragraph_paint_hash(text_draw, input.text_scale, stage.atlas.generation());
        let text = (text_draw, input.raster_rect, input.text_scale);
        let draw = (kind, scissor, input.viewport);
        let Some(idx) = idx else {
            return self.replace_entry((None, paint_hash), text, draw, stage, glyph_cmds, upload);
        };
        let Some(entry) = self.entries[idx].as_mut() else {
            return ParagraphEmitOutcome::Fallback;
        };
        if entry.paint_hash != paint_hash {
            return self.replace_entry(
                (Some(idx), paint_hash),
                text,
                draw,
                stage,
                glyph_cmds,
                upload,
            );
        }
        entry.last_frame = stage.frame;
        let line_count = text_draw.layout.line_count();
        let (matched, suffix) = self.match_lines(idx, text_draw, input.text_scale);
        if matched == 0 || matched * 2 < line_count {
            return self.replace_entry(
                (Some(idx), paint_hash),
                text,
                draw,
                stage,
                glyph_cmds,
                upload,
            );
        }
        self.emit_matched_plan(
            (idx, suffix),
            text,
            draw,
            stage,
            (glyph_instances, glyph_cmds),
            upload,
        )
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
        let slot = idx.unwrap_or_else(|| pick_eviction_slot(&self.entries));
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
        let count = suffix.map_or(self.matches.len(), |s| s.new_start);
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
                    let origin = [raster_rect.x, raster_rect.y];
                    let start = glyph_instances.plain.len();
                    match write_glyph_lines_once(
                        (text_draw, raster_rect, text_scale),
                        visible,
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
                                    &mut local_sink,
                                );
                            }
                        }
                        GlyphLineWrite::AtlasFull => {
                            glyph_cmds.cmds.truncate(cmds_start);
                            glyph_instances.plain.truncate(plain_start);
                            return ParagraphEmitOutcome::AtlasFull;
                        }
                        GlyphLineWrite::Unsupported => {
                            glyph_cmds.cmds.truncate(cmds_start);
                            glyph_instances.plain.truncate(plain_start);
                            return ParagraphEmitOutcome::Fallback;
                        }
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

fn paragraph_paint_hash(text_draw: &TextDraw, text_scale: f32, atlas_generation: u64) -> u64 {
    let mut state = default_hash::new();
    atlas_generation.hash(&mut state);
    text_draw.style_hash.hash(&mut state);
    text_draw.hash_glyph_paint(&mut state);
    text_draw.font_size.to_bits().hash(&mut state);
    text_scale.to_bits().hash(&mut state);
    state.finish()
}

fn pick_eviction_slot(entries: &[Option<RetainedParagraph>; MAX_RETAINED_PARAGRAPHS]) -> usize {
    let mut oldest = 0;
    let mut oldest_frame = u64::MAX;
    for (i, slot) in entries.iter().enumerate() {
        let Some(entry) = slot.as_ref() else {
            return i;
        };
        if entry.last_frame < oldest_frame {
            oldest_frame = entry.last_frame;
            oldest = i;
        }
    }
    oldest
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
