use cranpose_render_common::{
    glyph_mask::GlyphMaskKey,
    text_atlas::{DrawAtlasGlyphs, draw_plain_solid_text},
    text_mask_gamma::TextLuminance,
};
use cranpose_text::{FontHinting, GlyphId, PlainRunGlyphs, Typeface};
use cranpose_ui_graphics::{Color, Rect, whole};

use super::{
    GlyphInstance, GlyphQuads, GlyphRunBounds, RETAINED_TEXT_GLYPH_RUN_MIN_QUADS, TargetRect,
    ViewportUniformParams, glyph_cut_edges,
    glyph_draws::unclipped_glyph_bounds,
    glyph_instance::GlyphColor,
    glyph_table::{GLYPH_TABLE_SLOTS_WORDS, GlyphStyle, GlyphStyleKey, GlyphTable},
    text_glyph_cache::{
        RunCut, cut_run_in_place, reach_within_viewport_and_clip, text_draw_scissor, within_edges,
    },
    text_raster_geometry_at,
    text_resources::unclipped_interior_fits,
};
use crate::scene::TextDraw;

// Immutable per-pass view of `GlyphTable` shared across scoped worker threads
// while compiling plain unclipped texts into local quad vectors.
#[derive(Clone, Copy)]
pub(crate) struct GlyphTableSnapshot<'a> {
    pub(super) table: &'a GlyphTable,
    pub(super) hinting: FontHinting,
}

#[derive(Clone, Copy)]
pub(crate) struct SnapshotTextRun {
    pub(crate) quads: GlyphQuads,
    pub(crate) bounds: TargetRect,
    pub(crate) written: usize,
}

pub(crate) enum SnapshotTextOutcome {
    Empty,
    Drawn(SnapshotTextRun),
    Fallback,
}

struct SnapshotStyle {
    number: Option<GlyphStyle>,
    color: GlyphColor,
}

struct SnapshotGlyphWriter<'a> {
    table: &'a GlyphTable,
    quads: &'a mut Vec<GlyphInstance>,
    used_slots: &'a mut [u64; GLYPH_TABLE_SLOTS_WORDS],
    origin: [f32; 2],
    bounds: GlyphRunBounds,
    missed: bool,
}

impl DrawAtlasGlyphs for SnapshotGlyphWriter<'_> {
    type Style = SnapshotStyle;

    #[inline]
    fn style(&mut self, masks: GlyphMaskKey, color: Color) -> SnapshotStyle {
        let color = GlyphColor::of(color);
        let key = GlyphStyleKey {
            masks,
            luminance: TextLuminance::of_srgb(color.rgb()),
        };
        let number = self.table.lookup_style(key);
        if number.is_none() {
            self.missed = true;
        }
        SnapshotStyle { number, color }
    }

    #[inline]
    fn draw(
        &mut self,
        style: &SnapshotStyle,
        _typeface: &Typeface,
        glyph: GlyphId,
        at: (i32, i32),
    ) {
        if self.missed || style.color.is_transparent() {
            return;
        }
        let Some(number) = style.number else {
            self.missed = true;
            return;
        };
        let Some((slot_index, place)) = self.table.lookup_place(number, glyph) else {
            self.missed = true;
            return;
        };
        self.used_slots[slot_index >> 6] |= 1u64 << (slot_index & 63);
        place.write(
            style.color,
            || [at.0, at.1],
            self.origin,
            self.quads,
            &mut self.bounds,
        );
    }

    #[inline]
    fn draw_plain_run(
        &mut self,
        style: &SnapshotStyle,
        _typeface: &Typeface,
        glyphs: PlainRunGlyphs<'_>,
        scale: f32,
        y: i32,
    ) -> bool {
        if self.missed || style.color.is_transparent() {
            return true;
        }
        let Some(number) = style.number else {
            self.missed = true;
            return true;
        };
        let mut bounds = self.bounds;
        for (glyph, x) in glyphs {
            let Some((index, place)) = self.table.lookup_place(number, glyph) else {
                self.missed = true;
                return true;
            };
            self.used_slots[index >> 6] |= 1u64 << (index & 63);
            place.write(
                style.color,
                || [whole::round_to_i32(x * scale), y],
                self.origin,
                self.quads,
                &mut bounds,
            );
        }
        self.bounds = bounds;
        true
    }
}

impl GlyphTableSnapshot<'_> {
    pub(crate) fn write_plain_text(
        self,
        (text_draw, logical): (&TextDraw, (Rect, f32)),
        (viewport, root_scale): (ViewportUniformParams, f32),
        quads: &mut Vec<GlyphInstance>,
        used_slots: &mut [u64; GLYPH_TABLE_SLOTS_WORDS],
    ) -> SnapshotTextOutcome {
        if !text_draw.static_motion() {
            return SnapshotTextOutcome::Fallback;
        }
        let (_, raster_rect, _, text_scale, _) =
            text_raster_geometry_at(text_draw, logical, root_scale);
        let reach = text_draw.glyph_reach(raster_rect, text_scale);
        if !viewport.transform.is_identity()
            || text_draw.layout.glyph_count() >= RETAINED_TEXT_GLYPH_RUN_MIN_QUADS
        {
            return SnapshotTextOutcome::Fallback;
        }
        // The reach goes past the ink, so a text that fills its clip reaches
        // over it: the glyphs written below tell whether the clip cuts any.
        let scissor = if reach_within_viewport_and_clip(text_draw, reach, &viewport, root_scale) {
            None
        } else {
            let shown = shown_part(text_draw, reach, (viewport, root_scale));
            if shown.is_none() {
                return SnapshotTextOutcome::Empty;
            }
            shown
        };
        let origin = [raster_rect.x, raster_rect.y];
        let start = quads.len();
        let mut writer = SnapshotGlyphWriter {
            table: self.table,
            quads,
            used_slots,
            origin,
            bounds: GlyphRunBounds::EMPTY,
            missed: false,
        };
        let request = text_draw.raster_request(raster_rect, text_scale);
        if !draw_plain_solid_text(request, self.hinting, &mut writer) || writer.missed {
            quads.truncate(start);
            return SnapshotTextOutcome::Fallback;
        }
        let bounds = writer.bounds;
        let covered = bounds.at(origin);
        let drawn = match scissor {
            None => unclipped_interior_fits(
                reach,
                covered,
                bounds,
                quads.len() - start,
                viewport.offset,
            )
            .then(|| unclipped_glyph_bounds(covered, viewport.offset)),
            Some(scissor) => cut_to_clip(
                text_draw,
                (raster_rect, bounds, scissor),
                (viewport, root_scale),
                (quads, start),
            ),
        };
        let Some(bounds) = drawn else {
            quads.truncate(start);
            return SnapshotTextOutcome::Fallback;
        };
        let written = quads.len() - start;
        if written == 0 {
            return SnapshotTextOutcome::Empty;
        }
        let at = [origin[0], origin[1], origin[0], origin[1]];
        SnapshotTextOutcome::Drawn(SnapshotTextRun {
            quads: GlyphQuads::plain_at(at, viewport.offset),
            bounds,
            written,
        })
    }
}

// Out of line, as the next one: the loop that writes the glyphs of the texts
// away from their clips keeps its registers.
#[cold]
#[inline(never)]
fn shown_part(
    text_draw: &TextDraw,
    reach: Rect,
    (viewport, root_scale): (ViewportUniformParams, f32),
) -> Option<TargetRect> {
    text_draw_scissor(text_draw, reach, root_scale, &viewport)
}

// Leaves of the glyphs in `quads` from `start` on, which cover `bounds` at
// `raster_rect`, what the text's clip shows. Returns the target pixels they
// then cover, or `None` for a run that needs its scissor.
#[cold]
#[inline(never)]
fn cut_to_clip(
    text_draw: &TextDraw,
    (raster_rect, bounds, scissor): (Rect, GlyphRunBounds, TargetRect),
    (viewport, root_scale): (ViewportUniformParams, f32),
    (quads, start): (&mut Vec<GlyphInstance>, usize),
) -> Option<TargetRect> {
    let clip = text_draw.clip();
    let edges = glyph_cut_edges(clip, scissor, &viewport, root_scale);
    let covered = bounds.at([raster_rect.x, raster_rect.y]);
    if within_edges(covered, edges)
        && bounds.within_viewport(raster_rect, clip, viewport, root_scale)
    {
        return Some(unclipped_glyph_bounds(covered, viewport.offset));
    }
    let cut = RunCut {
        clip,
        raster_rect,
        bounds,
        scissor,
        edges,
    };
    cut_run_in_place((quads, start), &cut, (viewport, root_scale))
}
