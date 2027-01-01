use std::num::NonZeroU32;

use crate::{
    idle_pool::IDLE_FRAMES,
    render::{GlyphDrawCmd, TargetRect, ViewportUniformParams},
};

// Most glyph and image draws held back at once; past this they draw, so a
// long stretch of shapes checks each against a bounded list.
const MAX_HELD_DRAWS: usize = 256;

// Log2 of the side, in target pixels, of the cells [`HeldDraws`] marks.
const BAND_SHIFT: u32 = 6;
const BAND_CELLS: u32 = u64::BITS;

// Held draws at most this many columns wide are chained in each column they
// touch; wider ones sit once in each band's list of wide draws.
const CHAINED_COLUMNS: u32 = 8;

// Target-pixel rect stored as inclusive-exclusive `[x0, y0, x1, y1]` so
// overlap tests need no additions.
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
    ((b[0] < a[2]) & (b[1] < a[3])) && ((a[0] < b[2]) & (a[1] < b[3]))
}

#[inline]
fn edge_cells(rect: RectEdges) -> (std::ops::Range<usize>, (u32, u32)) {
    let row0 = (rect[1] >> BAND_SHIFT) as usize;
    let row1 = (rect[3].saturating_sub(1).max(rect[1]) >> BAND_SHIFT) as usize;
    let col0 = (rect[0] >> BAND_SHIFT).min(BAND_CELLS - 1);
    let col1 = (rect[2].saturating_sub(1).max(rect[0]) >> BAND_SHIFT).min(BAND_CELLS - 1);
    (row0..row1 + 1, (col0, col1))
}

#[inline]
fn column_mask((first, last): (u32, u32)) -> u64 {
    (u64::MAX << first) & (u64::MAX >> (BAND_CELLS - 1 - last))
}

// One 64 px band of a lane.
struct Band {
    narrow: u64,
    heads: [Option<NonZeroU32>; BAND_CELLS as usize],
    wide: u64,
    wide_draws: Vec<RectEdges>,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            narrow: 0,
            heads: [None; BAND_CELLS as usize],
            wide: 0,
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
        let (rows, cols) = edge_cells(rect);
        if self.bands.len() < rows.end {
            self.grow(rows.end);
        }
        self.used = self.used.max(rows.end);
        let mask = column_mask(cols);
        let (first, last) = cols;
        if last - first >= CHAINED_COLUMNS {
            for band in &mut self.bands[rows] {
                band.wide |= mask;
                band.wide_draws.push(rect);
            }
            return;
        }
        let mut entries = u32::try_from(self.entries.len()).expect("held cell entries fit u32");
        for band in &mut self.bands[rows] {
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

    // A held draw that shares a pixel with `rect` shares a 64×64 cell with it.
    #[inline(never)]
    fn overlaps_in_cells(&self, rect: RectEdges) -> bool {
        let (rows, cols) = edge_cells(rect);
        let end = rows.end.min(self.used);
        if rows.start >= end {
            return false;
        }
        let mask = column_mask(cols);
        for band in &self.bands[rows.start..end] {
            if (band.wide & mask) != 0
                && band
                    .wide_draws
                    .iter()
                    .any(|&held| edges_overlap(held, rect))
            {
                return true;
            }
            let mut narrow = band.narrow & mask;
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

// Consecutive labels often share a row. A shape that misses a block's
// bounds skips all its labels. A hit still needs the exact label bounds.
struct FrontBlock {
    union: RectEdges,
    draws: [RectEdges; 8],
    len: usize,
}

// Text-only runs fill the front lane without ever testing it.
struct FrontDraws {
    union: RectEdges,
    blocks: Vec<FrontBlock>,
}

impl Default for FrontDraws {
    fn default() -> Self {
        Self {
            union: EMPTY_EDGES,
            blocks: Vec::new(),
        }
    }
}

impl FrontDraws {
    #[inline]
    fn mark_edges(&mut self, rect: RectEdges) {
        self.union = edges_union(self.union, rect);
        if let Some(block) = self.blocks.last_mut()
            && block.len < block.draws.len()
        {
            block.union = edges_union(block.union, rect);
            block.draws[block.len] = rect;
            block.len += 1;
        } else {
            self.blocks.push(FrontBlock {
                union: rect,
                draws: [rect; 8],
                len: 1,
            });
        }
    }

    #[inline]
    fn overlaps_edges(&self, rect: RectEdges) -> bool {
        edges_overlap(self.union, rect) && self.overlaps_blocks(rect)
    }

    #[inline(never)]
    fn overlaps_blocks(&self, rect: RectEdges) -> bool {
        self.blocks.iter().rev().any(|block| {
            edges_overlap(block.union, rect)
                && block.draws[..block.len]
                    .iter()
                    .any(|&held| edges_overlap(held, rect))
        })
    }

    fn clear(&mut self) {
        self.blocks.clear();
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

// The held image commands and the viewport they draw under.
pub(super) struct HeldImages {
    pub(super) cmds: std::ops::Range<usize>,
    pub(super) viewport: ViewportUniformParams,
    // Whether no two of the images share a pixel.
    pub(super) apart: bool,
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
    images: Option<HeldImages>,
    // How many draws are held.
    held: usize,
    // The held images alone, which `front` holds too.
    image_cells: LaneCells,
    front: FrontDraws,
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
            self.front.mark_edges(edges_of(rect));
            self.held += 1;
        }
    }

    // Mixed runs need per-command bounds to group turned glyphs at flush.
    pub(super) fn note_non_plain_front(&mut self) {
        self.has_non_plain_front = true;
    }

    // Atlas members are upright. A retained draw earlier in the batch cannot
    // prevent two adjacent shared draws in those slots from joining.
    pub(super) fn front_merge_start(
        &self,
        cmds_len: usize,
        slot: Option<&TargetRect>,
    ) -> Option<usize> {
        let cmds = self.cmds.as_ref()?;
        (cmds.end == cmds_len
            && (slot.is_some() || !self.has_non_plain_front)
            && !self.full()
            && !self.has_behind()
            && self.images.is_none())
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
        let edges = edges_of(bounds);
        self.images = Some(match self.images.take() {
            Some(held) => HeldImages {
                cmds: held.cmds.start..cmds.end,
                viewport,
                apart: held.apart && !self.image_cells.overlaps_edges(edges),
            },
            None => HeldImages {
                cmds,
                viewport,
                apart: true,
            },
        });
        self.image_cells.mark_edges(edges);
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
        self.front.blocks.is_empty() && self.shapes.is_empty() && self.glyphs.is_empty()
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
        let behind = (self.images.is_some() || self.has_behind())
            && cmds.iter().any(|cmd| {
                let edges = edges_of(cmd.bounds());
                self.image_cells.overlaps_edges(edges)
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

    // The viewport the held images draw under.
    pub(super) fn image_viewport(&self) -> Option<ViewportUniformParams> {
        self.images.as_ref().map(|images| images.viewport)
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
        self.image_cells.clear();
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
            self.image_cells.release_storage();
            self.front = FrontDraws::default();
            self.shapes.release_storage();
            self.glyphs.release_storage();
            self.idle_frames = 0;
        }
    }
}

// The commands [`HeldDraws::take`] hands back to draw.
pub(super) struct HeldCmds {
    pub(super) glyphs: Option<std::ops::Range<usize>>,
    pub(super) images: Option<HeldImages>,
    // Whether runs or glyphs are held behind them.
    pub(super) behind: bool,
}
