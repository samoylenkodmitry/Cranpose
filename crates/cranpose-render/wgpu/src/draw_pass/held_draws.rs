use std::num::NonZeroU32;

use crate::{
    idle_pool::IDLE_FRAMES,
    render::{GlyphDrawCmd, TargetRect, ViewportUniformParams},
};

// Most glyph and image draws held back at once; past this they draw, so a
// long stretch of shapes checks each against a bounded list.
const MAX_HELD_DRAWS: usize = 256;

// Log2 of the height of one sub-row (16 px) and one band/column (64 px).
// Four 16 px sub-rows make one 64 px band, sharing its 64-bit column mask
// in the same cache line as `narrow` and `wide`, so vertically separated
// labels in one band reject before chasing any column's entry chain.
const SUB_ROW_SHIFT: u32 = 4;
const BAND_SHIFT: u32 = 6;
const BAND_CELLS: u32 = u64::BITS;

// Held draws at most this many columns wide are chained in each column they
// touch; wider ones sit once in each band's list of wide draws.
const CHAINED_COLUMNS: u32 = 8;

// Target-pixel rect stored as inclusive-exclusive `[x0, y0, x1, y1]` so
// overlap tests need no additions and evaluate branch-free with `&`.
type RectEdges = [u32; 4];

const EMPTY_EDGES: RectEdges = [u32::MAX, u32::MAX, 0, 0];

#[inline]
fn edges_of((x, y, width, height): TargetRect) -> RectEdges {
    [x, y, x.saturating_add(width), y.saturating_add(height)]
}

#[inline]
fn edges_from_packed(xy: u64, wh: u64) -> RectEdges {
    let xy = xy.to_le_bytes();
    let wh = wh.to_le_bytes();
    let x = u32::from_le_bytes([xy[0], xy[1], xy[2], xy[3]]);
    let y = u32::from_le_bytes([xy[4], xy[5], xy[6], xy[7]]);
    let w = u32::from_le_bytes([wh[0], wh[1], wh[2], wh[3]]);
    let h = u32::from_le_bytes([wh[4], wh[5], wh[6], wh[7]]);
    [x, y, x.saturating_add(w), y.saturating_add(h)]
}

#[inline]
fn edges_union(a: RectEdges, b: RectEdges) -> RectEdges {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

#[inline]
fn edges_overlap(a: RectEdges, b: RectEdges) -> bool {
    (a[0] < b[2]) & (b[0] < a[2]) & (a[1] < b[3]) & (b[1] < a[3])
}

#[inline]
fn sub_row_span(rect: RectEdges) -> (usize, usize) {
    let first = (rect[1] >> SUB_ROW_SHIFT) as usize;
    let last = (rect[3].saturating_sub(1).max(rect[1]) >> SUB_ROW_SHIFT) as usize;
    (first, last)
}

#[inline]
fn col_span(rect: RectEdges) -> (u32, u32) {
    let first = (rect[0] >> BAND_SHIFT).min(BAND_CELLS - 1);
    let last = (rect[2].saturating_sub(1).max(rect[0]) >> BAND_SHIFT).min(BAND_CELLS - 1);
    (first, last)
}

#[inline]
fn column_mask((first, last): (u32, u32)) -> u64 {
    (u64::MAX << first) & (u64::MAX >> (BAND_CELLS - 1 - last))
}

#[inline]
fn mark_sub_rows(sub_rows: &mut [u64; 4], band: usize, (r0, r1): (usize, usize), mask: u64) {
    let base = band << 2;
    let lo = r0.saturating_sub(base) & 3;
    let hi = (r1 - base).min(3);
    sub_rows[lo] |= mask;
    sub_rows[hi] |= mask;
    if hi - lo > 1 {
        sub_rows[1] |= mask;
        sub_rows[2] |= mask;
    }
}

// One 64 px band of a lane, with four 16 px sub-row column masks in the same
// cache line as `narrow` and `wide`.
#[repr(C)]
struct Band {
    sub_rows: [u64; 4],
    narrow: u64,
    wide: u64,
    heads: [Option<NonZeroU32>; BAND_CELLS as usize],
    wide_draws: Vec<RectEdges>,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            sub_rows: [0; 4],
            narrow: 0,
            wide: 0,
            heads: [None; BAND_CELLS as usize],
            wide_draws: Vec::new(),
        }
    }
}

// The target pixels one lane of held draws touches.
pub(super) struct LaneCells {
    union: RectEdges,
    bands: Vec<Band>,
    used: usize,
    entries: Vec<(RectEdges, Option<NonZeroU32>)>,
}

impl Default for LaneCells {
    fn default() -> Self {
        Self {
            union: EMPTY_EDGES,
            bands: Vec::new(),
            used: 0,
            entries: Vec::new(),
        }
    }
}

impl LaneCells {
    #[inline]
    pub(super) fn mark(&mut self, rect: TargetRect) {
        self.mark_edges(edges_of(rect));
    }

    #[inline(never)]
    fn mark_edges(&mut self, rect: RectEdges) {
        self.union = edges_union(self.union, rect);
        let (r0, r1) = sub_row_span(rect);
        let b0 = r0 >> 2;
        let b1 = r1 >> 2;
        let bands_end = b1 + 1;
        if self.bands.len() < bands_end {
            self.grow(bands_end);
        }
        self.used = self.used.max(bands_end);
        let cols = col_span(rect);
        let mask = column_mask(cols);
        let (first, last) = cols;
        if last - first >= CHAINED_COLUMNS {
            for (b, band) in (b0..=b1).zip(&mut self.bands[b0..=b1]) {
                mark_sub_rows(&mut band.sub_rows, b, (r0, r1), mask);
                band.wide |= mask;
                band.wide_draws.push(rect);
            }
            return;
        }
        let mut entries = u32::try_from(self.entries.len()).expect("held cell entries fit u32");
        for (b, band) in (b0..=b1).zip(&mut self.bands[b0..=b1]) {
            mark_sub_rows(&mut band.sub_rows, b, (r0, r1), mask);
            band.narrow |= mask;
            for head in &mut band.heads[first as usize..=last as usize] {
                entries += 1;
                self.entries.push((rect, *head));
                *head = NonZeroU32::new(entries);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, bands_end: usize) {
        self.bands.resize_with(bands_end, Band::default);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.used == 0
    }

    // Whether a draw touching `rect` would cover a held draw. Most lanes hold
    // nothing near it.
    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(super) fn overlaps(&self, rect: TargetRect) -> bool {
        self.overlaps_edges(edges_of(rect))
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn overlaps_edges(&self, rect: RectEdges) -> bool {
        edges_overlap(self.union, rect) && self.overlaps_in_cells(rect)
    }

    // A held draw that shares a pixel with `rect` shares a 16×64 cell with it.
    #[inline(never)]
    fn overlaps_in_cells(&self, rect: RectEdges) -> bool {
        let (r0, r1) = sub_row_span(rect);
        let b0 = r0 >> 2;
        let bands_end = ((r1 >> 2) + 1).min(self.used);
        if b0 >= bands_end {
            return false;
        }
        let mask = column_mask(col_span(rect));
        for (b, band) in (b0..bands_end).zip(&self.bands[b0..bands_end]) {
            let base = b << 2;
            let lo = r0.saturating_sub(base) & 3;
            let hi = (r1 - base).min(3);
            let mut sub_mask = band.sub_rows[lo] | band.sub_rows[hi];
            if hi - lo > 1 {
                sub_mask |= band.sub_rows[1] | band.sub_rows[2];
            }
            let col_hits = sub_mask & mask;
            if col_hits == 0 {
                continue;
            }
            if (band.wide & col_hits) != 0
                && band
                    .wide_draws
                    .iter()
                    .any(|&held| edges_overlap(held, rect))
            {
                return true;
            }
            let mut narrow = band.narrow & col_hits;
            while narrow != 0 {
                let column = narrow.trailing_zeros() as usize;
                narrow &= narrow - 1;
                let mut entry = band.heads[column];
                while let Some(at) = entry {
                    let (held, before) = self.entries[at.get() as usize - 1];
                    if edges_overlap(held, rect) {
                        return true;
                    }
                    entry = before;
                }
            }
        }
        false
    }

    pub(super) fn clear(&mut self) {
        for band in &mut self.bands[..self.used] {
            let mut narrow = band.narrow;
            while narrow != 0 {
                let column = narrow.trailing_zeros() as usize;
                narrow &= narrow - 1;
                band.heads[column] = None;
            }
            band.sub_rows = [0; 4];
            band.narrow = 0;
            band.wide = 0;
            band.wide_draws.clear();
        }
        self.used = 0;
        self.entries.clear();
        self.union = EMPTY_EDGES;
    }

    fn release_storage(&mut self) {
        self.bands.clear();
        self.bands.shrink_to_fit();
        self.used = 0;
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.union = EMPTY_EDGES;
    }
}

// Where a shape goes among the held draws.
#[derive(Debug, PartialEq)]
pub(super) enum ShapeLane {
    // Into the open chunk: it overlaps no held draw.
    Chunk,
    // Held behind the glyphs and images it overlaps, within these pixels.
    Behind(TargetRect),
    // After everything held is drawn.
    Flush,
}

// Where the glyph draws of a text go among the held draws.
#[derive(PartialEq)]
pub(super) enum GlyphLane {
    Front,
    Behind,
    Flush,
}

// Glyph and src-over image draws held back so the shapes after them keep
// filling one arena chunk: the text and avatar of a card no longer split
// the backgrounds around them into draws of their own. The held draws
// lie in lanes, drawn in this order after the chunk's shapes so far: glyphs
// and images in front, then the shapes behind them, then glyphs behind
// those. An item joins the first lane of its kind that no later lane holds
// a draw it overlaps; one that fits none draws everything held first, so
// nothing is reordered past a pixel it shares. The glyphs in front draw
// before the images, so an image may lie over held glyphs and a text that
// lies over a held image goes behind the shapes.
#[derive(Default)]
pub(crate) struct HeldDraws {
    cmds: Option<std::ops::Range<usize>>,
    has_non_plain_front: bool,
    // The held image commands and the viewport they draw under.
    images: Option<(std::ops::Range<usize>, ViewportUniformParams)>,
    // How many draws are held.
    held: usize,
    // The target pixels the held images touch.
    image_bounds: Vec<RectEdges>,
    front: LaneCells,
    shapes: LaneCells,
    glyphs: LaneCells,
    used_this_frame: bool,
    idle_frames: u64,
}

impl HeldDraws {
    // Holds the glyph commands at `cmds`, which touch `bounds`.
    pub(super) fn hold(
        &mut self,
        cmds: std::ops::Range<usize>,
        bounds: impl IntoIterator<Item = TargetRect>,
    ) {
        self.used_this_frame = true;
        self.cmds = Some(match self.cmds.take() {
            Some(held) => held.start..cmds.end,
            None => cmds,
        });
        for rect in bounds {
            self.front.mark(rect);
            self.held += 1;
        }
    }

    // Marks that a non-plain glyph command (turned or retained) entered `Front`,
    // stopping eager front coalescing until flush so `group_glyph_kinds` sees
    // exact per-command bounds.
    pub(super) fn note_non_plain_front(&mut self) {
        self.has_non_plain_front = true;
    }

    // Start of the held front glyph commands when a new plain shared command
    // may coalesce directly into the tail command in `Front` without reordering
    // past images, behind-lane draws, non-plain front draws, or `MAX_HELD_DRAWS`.
    pub(super) fn front_merge_start(&self, cmds_len: usize) -> Option<usize> {
        let cmds = self.cmds.as_ref()?;
        (cmds.end == cmds_len
            && !self.has_non_plain_front
            && !self.full()
            && !self.has_behind()
            && self.image_bounds.is_empty())
        .then_some(cmds.start)
    }

    // Records the bounds of a glyph draw that coalesced directly into the tail
    // held front command. Packed as two `u64` words to avoid stack-forwarding
    // stalls across `GlyphCmdSink`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn hold_merged_front_packed(&mut self, xy: u64, wh: u64) {
        self.used_this_frame = true;
        self.front.mark_edges(edges_from_packed(xy, wh));
        self.held += 1;
    }

    // Holds the image command at `cmds`, drawn under `viewport` within
    // `bounds`.
    pub(super) fn hold_image(
        &mut self,
        cmds: std::ops::Range<usize>,
        viewport: ViewportUniformParams,
        bounds: TargetRect,
    ) {
        self.used_this_frame = true;
        let cmds = match self.images.take() {
            Some((held, _)) => held.start..cmds.end,
            None => cmds,
        };
        self.images = Some((cmds, viewport));
        let edges = edges_of(bounds);
        self.image_bounds.push(edges);
        self.front.mark_edges(edges);
        self.held += 1;
    }

    // Holds a run of shapes that touches `reach` behind the glyphs and images.
    pub(super) fn hold_shapes(&mut self, reach: TargetRect) {
        self.shapes.mark(reach);
        self.held += 1;
    }

    // Holds glyph draws that touch `bounds` behind the held shapes.
    pub(super) fn hold_behind(&mut self, bounds: impl IntoIterator<Item = TargetRect>) {
        for rect in bounds {
            self.glyphs.mark(rect);
            self.held += 1;
        }
    }

    // Whether nothing is held.
    pub(super) fn is_empty(&self) -> bool {
        self.front.is_empty() && self.shapes.is_empty() && self.glyphs.is_empty()
    }

    // Whether a draw touching `rect` would cover a held draw.
    pub(super) fn overlaps(&self, rect: TargetRect) -> bool {
        let edges = edges_of(rect);
        self.front.overlaps_edges(edges)
            || self.shapes.overlaps_edges(edges)
            || self.glyphs.overlaps_edges(edges)
    }

    // Where a run of shapes that can reach `reach` goes. It goes behind the
    // held draws it overlaps unless it overlaps held glyphs that draw after
    // its lane.
    pub(super) fn place_shapes(&self, reach: Option<TargetRect>) -> ShapeLane {
        let Some(reach) = reach else {
            return ShapeLane::Chunk;
        };
        let edges = edges_of(reach);
        if self.front.overlaps_edges(edges) || self.shapes.overlaps_edges(edges) {
            if self.full() || self.glyphs.overlaps_edges(edges) {
                ShapeLane::Flush
            } else {
                ShapeLane::Behind(reach)
            }
        } else if self.glyphs.overlaps_edges(edges) {
            ShapeLane::Flush
        } else {
            ShapeLane::Chunk
        }
    }

    // Where the glyph draws `cmds` of a text go: behind the shapes when they
    // overlap held images or shapes, or glyphs behind those, and the text
    // can wait there; else after everything held is drawn.
    pub(super) fn place_glyphs(&self, cmds: &[GlyphDrawCmd]) -> GlyphLane {
        if self.full() {
            return GlyphLane::Flush;
        }
        let behind = (!self.image_bounds.is_empty() || self.has_behind())
            && cmds.iter().any(|cmd| {
                let edges = edges_of(cmd.bounds());
                self.covers_image_edges(edges)
                    || self.shapes.overlaps_edges(edges)
                    || self.glyphs.overlaps_edges(edges)
            });
        match (behind, cmds.iter().all(GlyphDrawCmd::takes_shared_plain)) {
            (false, _) => GlyphLane::Front,
            (true, true) => GlyphLane::Behind,
            (true, false) => GlyphLane::Flush,
        }
    }

    // Whether a draw touching `rect` overlaps one held behind the images.
    pub(super) fn overlaps_behind(&self, rect: TargetRect) -> bool {
        let edges = edges_of(rect);
        self.shapes.overlaps_edges(edges) || self.glyphs.overlaps_edges(edges)
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn covers_image_edges(&self, rect: RectEdges) -> bool {
        self.image_bounds
            .iter()
            .any(|&held| edges_overlap(held, rect))
    }

    // The viewport the held images draw under.
    pub(super) fn image_viewport(&self) -> Option<ViewportUniformParams> {
        self.images.as_ref().map(|(_, viewport)| *viewport)
    }

    pub(super) fn full(&self) -> bool {
        self.held >= MAX_HELD_DRAWS
    }

    // Whether runs or glyphs are held behind the glyphs and images.
    pub(super) fn has_behind(&self) -> bool {
        !self.shapes.is_empty() || !self.glyphs.is_empty()
    }

    pub(super) fn take(&mut self) -> HeldCmds {
        let behind = self.has_behind();
        self.held = 0;
        self.has_non_plain_front = false;
        self.image_bounds.clear();
        self.front.clear();
        self.shapes.clear();
        self.glyphs.clear();
        HeldCmds {
            glyphs: self.cmds.take(),
            images: self.images.take(),
            behind,
        }
    }

    pub(crate) fn end_frame(&mut self) {
        if std::mem::take(&mut self.used_this_frame) {
            self.idle_frames = 0;
            return;
        }
        self.idle_frames = self.idle_frames.saturating_add(1);
        if self.idle_frames > IDLE_FRAMES {
            self.image_bounds.clear();
            self.image_bounds.shrink_to_fit();
            self.front.release_storage();
            self.shapes.release_storage();
            self.glyphs.release_storage();
            self.idle_frames = 0;
        }
    }
}

// The commands [`HeldDraws::take`] hands back to draw.
pub(super) struct HeldCmds {
    pub(super) glyphs: Option<std::ops::Range<usize>>,
    pub(super) images: Option<(std::ops::Range<usize>, ViewportUniformParams)>,
    // Whether runs or glyphs are held behind them.
    pub(super) behind: bool,
}
