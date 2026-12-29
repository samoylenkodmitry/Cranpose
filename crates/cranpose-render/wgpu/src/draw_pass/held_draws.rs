use std::num::NonZeroU32;

use crate::{
    idle_pool::IDLE_FRAMES,
    render::{GlyphDrawCmd, TargetRect, ViewportUniformParams},
    scissor::{target_rect_union, target_rects_overlap},
};

/// Most glyph and image draws held back at once; past this they draw, so a
/// long stretch of shapes checks each against a bounded list.
const MAX_HELD_DRAWS: usize = 256;

/// Log2 of the side, in target pixels, of the cells [`HeldDraws`] marks.
const HELD_CELL_SHIFT: u32 = 6;

// Cells to a band: one for each bit of a band's mask of columns.
const BAND_CELLS: u32 = u64::BITS;

// The cells `rect` touches: its rows, and the first and the last of its
// columns, where columns past the 63rd count as that one. An empty side counts
// as one pixel: `target_rects_overlap` lets a rect that thin overlap one it lies
// inside, and the pixel it stands on is in that one too.
#[inline]
fn held_cells(rect: TargetRect) -> (std::ops::Range<usize>, (u32, u32)) {
    let (x, y, width, height) = rect;
    let last = |from: u32, length: u32| from.saturating_add(length.max(1) - 1) >> HELD_CELL_SHIFT;
    let column = |cell: u32| cell.min(BAND_CELLS - 1);
    (
        (y >> HELD_CELL_SHIFT) as usize..last(y, height) as usize + 1,
        (column(x >> HELD_CELL_SHIFT), column(last(x, width))),
    )
}

// The bits of the columns from `first` to `last` in a band's mask.
#[inline]
fn column_mask((first, last): (u32, u32)) -> u64 {
    (u64::MAX << first) & (u64::MAX >> (BAND_CELLS - 1 - last))
}

// The columns set in `mask`, lowest first.
fn set_columns(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (mask != 0).then(|| {
            let column = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            column
        })
    })
}

// Held draws at most this many cells wide are chained in each cell they
// touch; wider ones, such as a text line across the window, sit once in each
// band's list of wide draws.
const CHAINED_COLUMNS: u32 = 8;

// One band of cell rows of a lane.
struct Band {
    // The cell columns the band's narrow held draws touch, and per column
    // the last entry of a narrow held draw touching that cell.
    narrow: u64,
    heads: [Option<NonZeroU32>; BAND_CELLS as usize],
    // The cell columns its wide held draws touch, and their pixels.
    wide: u64,
    wide_draws: Vec<TargetRect>,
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
#[derive(Default)]
pub(super) struct LaneCells {
    union: Option<TargetRect>,
    // The bands of cell rows, of which the first `used` hold draws. A shape
    // is checked only against the narrow draws of the cells it touches and
    // the wide draws of its bands. A list's tickers held a few hundred glyph
    // draws, and a card grid's held glyphs filled whole bands, which every
    // background after them was checked against.
    bands: Vec<Band>,
    used: usize,
    // A narrow held draw's pixels once for each cell it touches, with the
    // entry of the draw before it in that cell, counted from one.
    entries: Vec<(TargetRect, Option<NonZeroU32>)>,
}

impl LaneCells {
    pub(super) fn mark(&mut self, rect: TargetRect) {
        self.union = Some(
            self.union
                .map_or(rect, |union| target_rect_union(union, rect)),
        );
        let (rows, columns) = held_cells(rect);
        if self.bands.len() < rows.end {
            self.grow(rows.end);
        }
        self.used = self.used.max(rows.end);
        let mask = column_mask(columns);
        let (first, last) = columns;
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
    fn grow(&mut self, bands: usize) {
        self.bands.resize_with(bands, Band::default);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.union.is_none()
    }

    // Whether a draw touching `rect` would cover a held draw. Most lanes hold
    // nothing near it.
    #[inline]
    pub(super) fn overlaps(&self, rect: TargetRect) -> bool {
        self.union
            .is_some_and(|union| target_rects_overlap(union, rect))
            && self.overlaps_in_cells(rect)
    }

    // A held draw that shares a pixel with `rect` shares that pixel's cell.
    #[inline(never)]
    fn overlaps_in_cells(&self, rect: TargetRect) -> bool {
        let (rows, columns) = held_cells(rect);
        let mask = column_mask(columns);
        let end = rows.end.min(self.used);
        let start = rows.start.min(end);
        self.bands[start..end].iter().any(|band| {
            (band.wide & mask != 0
                && band
                    .wide_draws
                    .iter()
                    .any(|held| target_rects_overlap(*held, rect)))
                || set_columns(band.narrow & mask).any(|column| {
                    let mut entry = band.heads[column];
                    while let Some(at) = entry {
                        let (held, before) = self.entries[at.get() as usize - 1];
                        if target_rects_overlap(held, rect) {
                            return true;
                        }
                        entry = before;
                    }
                    false
                })
        })
    }

    pub(super) fn clear(&mut self) {
        for band in &mut self.bands[..self.used] {
            for column in set_columns(band.narrow) {
                band.heads[column] = None;
            }
            band.narrow = 0;
            band.wide = 0;
            band.wide_draws.clear();
        }
        self.used = 0;
        self.entries.clear();
        self.union = None;
    }

    fn release_storage(&mut self) {
        self.bands.clear();
        self.bands.shrink_to_fit();
        self.used = 0;
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.union = None;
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

/// Glyph and src-over image draws held back so the shapes after them keep
/// filling one arena chunk: the text and avatar of a card no longer split
/// the backgrounds around them into draws of their own. The held draws
/// lie in lanes, drawn in this order after the chunk's shapes so far: glyphs
/// and images in front, then the shapes behind them, then glyphs behind
/// those, then layers over all of it. An item joins the first lane of its
/// kind that no later lane holds a draw it overlaps; one that fits none draws
/// everything held first, so nothing is reordered past a pixel it shares. The glyphs in front draw
/// before the images, so an image may lie over held glyphs and a text that
/// lies over a held image goes behind the shapes.
#[derive(Default)]
pub(crate) struct HeldDraws {
    cmds: Option<std::ops::Range<usize>>,
    has_non_plain_front: bool,
    /// The held image commands and the viewport they draw under.
    images: Option<(std::ops::Range<usize>, ViewportUniformParams)>,
    /// How many draws are held.
    held: usize,
    /// The target pixels the held images touch.
    image_bounds: Vec<TargetRect>,
    front: LaneCells,
    shapes: LaneCells,
    glyphs: LaneCells,
    layers: LaneCells,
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
            && self.layers.is_empty()
            && self.image_bounds.is_empty())
        .then_some(cmds.start)
    }

    // Records the bounds of a glyph draw that coalesced directly into the tail
    // held front command.
    pub(super) fn hold_merged_front(&mut self, bounds: TargetRect) {
        self.used_this_frame = true;
        self.front.mark(bounds);
        self.held += 1;
    }

    /// Holds the image command at `cmds`, drawn under `viewport` within
    /// `bounds`.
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
        self.image_bounds.push(bounds);
        self.front.mark(bounds);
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

    // Holds a layer's composite that touches `reach` over everything held.
    pub(super) fn hold_layer(&mut self, reach: TargetRect) {
        self.used_this_frame = true;
        self.layers.mark(reach);
        self.held += 1;
    }

    /// Whether nothing is held.
    pub(super) fn is_empty(&self) -> bool {
        self.front.is_empty() && !self.has_behind() && self.layers.is_empty()
    }

    /// Whether a draw touching `rect` would cover a held draw.
    pub(super) fn overlaps(&self, rect: TargetRect) -> bool {
        self.front.overlaps(rect) || self.overlaps_behind(rect)
    }

    // Where a run of shapes that can reach `reach` goes. It goes behind the
    // held draws it overlaps unless it overlaps held glyphs or layers that
    // draw after its lane.
    pub(super) fn place_shapes(&self, reach: Option<TargetRect>) -> ShapeLane {
        let Some(reach) = reach.filter(|reach| self.overlaps(*reach)) else {
            return ShapeLane::Chunk;
        };
        if self.full() || self.glyphs.overlaps(reach) || self.layers.overlaps(reach) {
            ShapeLane::Flush
        } else {
            ShapeLane::Behind(reach)
        }
    }

    // Where the glyph draws `cmds` of a text go: behind the shapes when they
    // overlap held images or shapes, or glyphs behind those, and the text
    // can wait there; else after everything held is drawn.
    pub(super) fn place_glyphs(&self, cmds: &[GlyphDrawCmd]) -> GlyphLane {
        if self.full() || cmds.iter().any(|cmd| self.layers.overlaps(cmd.bounds())) {
            return GlyphLane::Flush;
        }
        let behind = cmds.iter().any(|cmd| {
            let rect = cmd.bounds();
            self.covers_image(rect) || self.shapes.overlaps(rect) || self.glyphs.overlaps(rect)
        });
        match (behind, cmds.iter().all(GlyphDrawCmd::takes_shared_plain)) {
            (false, _) => GlyphLane::Front,
            (true, true) => GlyphLane::Behind,
            (true, false) => GlyphLane::Flush,
        }
    }

    // Whether a draw touching `rect` overlaps one held behind the images.
    pub(super) fn overlaps_behind(&self, rect: TargetRect) -> bool {
        self.shapes.overlaps(rect) || self.glyphs.overlaps(rect) || self.layers.overlaps(rect)
    }

    /// Whether glyphs touching `rect` would cover a held image.
    pub(super) fn covers_image(&self, rect: TargetRect) -> bool {
        self.image_bounds
            .iter()
            .any(|held| target_rects_overlap(*held, rect))
    }

    /// The viewport the held images draw under.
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
        self.layers.clear();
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
            self.layers.release_storage();
            self.idle_frames = 0;
        }
    }
}

/// The commands [`HeldDraws::take`] hands back to draw.
pub(super) struct HeldCmds {
    pub(super) glyphs: Option<std::ops::Range<usize>>,
    pub(super) images: Option<(std::ops::Range<usize>, ViewportUniformParams)>,
    // Whether runs or glyphs are held behind them.
    pub(super) behind: bool,
}
