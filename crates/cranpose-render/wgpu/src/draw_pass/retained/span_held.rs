// Fine 16x16 px spatial grid of held draws for retained-span compilation, so a
// large non-overlapping tile grid (thousands of tiles per chunk) stays in one
// draw call while dense overlapping stacks still flush in O(1).

use std::ops::Range;

use super::super::{GlyphLane, ShapeLane};
use crate::{
    render::{GlyphDrawCmd, TargetRect},
    scissor::target_rects_overlap,
};

const MAX_CELL_HELD: u8 = 32;
const MAX_WIDE_HELD: usize = 32;
const MAX_CELLS_PER_MARK: usize = 16;
const FINE_CELL_SHIFT: u32 = 4;
const GRID_COLS: usize = 256;
const GRID_MAX_ROW: usize = 255;
const NONE: u32 = u32::MAX;

fn target_rect_union(a: TargetRect, b: TargetRect) -> TargetRect {
    let left = a.0.min(b.0);
    let top = a.1.min(b.1);
    let right = (a.0 + a.2).max(b.0 + b.2);
    let bottom = (a.1 + a.3).max(b.1 + b.3);
    (left, top, right - left, bottom - top)
}

#[inline]
fn cell_bounds(rect: TargetRect) -> (usize, usize, usize, usize) {
    let (x, y, width, height) = rect;
    let c0 = ((x >> FINE_CELL_SHIFT) as usize).min(GRID_COLS - 1);
    let c1 = ((x.saturating_add(width.max(1) - 1) >> FINE_CELL_SHIFT) as usize).min(GRID_COLS - 1);
    let r0 = ((y >> FINE_CELL_SHIFT) as usize).min(GRID_MAX_ROW);
    let r1 = ((y.saturating_add(height.max(1) - 1) >> FINE_CELL_SHIFT) as usize).min(GRID_MAX_ROW);
    (r0, r1, c0, c1)
}

#[derive(Clone, Copy)]
struct CellEntry {
    rect: TargetRect,
    next: u32,
}

#[derive(Default)]
struct FineGridLane {
    union: Option<TargetRect>,
    rows_allocated: usize,
    cell_head: Vec<u32>,
    cell_len: Vec<u8>,
    touched: Vec<u32>,
    entries: Vec<CellEntry>,
    wide: Vec<TargetRect>,
    max_cell_len: u8,
}

impl FineGridLane {
    fn mark(&mut self, rect: TargetRect) {
        self.union = Some(
            self.union
                .map_or(rect, |union| target_rect_union(union, rect)),
        );
        let (r0, r1, c0, c1) = cell_bounds(rect);
        let cell_count = (r1 - r0 + 1) * (c1 - c0 + 1);
        if cell_count > MAX_CELLS_PER_MARK {
            self.wide.push(rect);
            return;
        }
        if r1 + 1 > self.rows_allocated {
            let new_len = (r1 + 1) * GRID_COLS;
            self.cell_head.resize(new_len, NONE);
            self.cell_len.resize(new_len, 0);
            self.rows_allocated = r1 + 1;
        }
        for row in r0..=r1 {
            let row_base = row * GRID_COLS;
            for col in c0..=c1 {
                let idx = row_base + col;
                let prev = self.cell_head[idx];
                if prev == NONE {
                    self.touched
                        .push(u32::try_from(idx).expect("grid cell index fits u32"));
                }
                let entry_idx = u32::try_from(self.entries.len()).expect("held entries fit u32");
                self.entries.push(CellEntry { rect, next: prev });
                self.cell_head[idx] = entry_idx;
                let len = self.cell_len[idx].saturating_add(1);
                self.cell_len[idx] = len;
                if len > self.max_cell_len {
                    self.max_cell_len = len;
                }
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.union.is_none()
    }

    fn is_dense(&self) -> bool {
        self.max_cell_len >= MAX_CELL_HELD || self.wide.len() >= MAX_WIDE_HELD
    }

    fn overlaps(&self, rect: TargetRect) -> bool {
        if !self
            .union
            .is_some_and(|union| target_rects_overlap(union, rect))
        {
            return false;
        }
        if self
            .wide
            .iter()
            .any(|held| target_rects_overlap(*held, rect))
        {
            return true;
        }
        if self.touched.is_empty() {
            return false;
        }
        let (r0, r1, c0, c1) = cell_bounds(rect);
        if r0 >= self.rows_allocated {
            return false;
        }
        let r1 = r1.min(self.rows_allocated - 1);
        let query_cells = (r1 - r0 + 1) * (c1 - c0 + 1);
        if query_cells > self.touched.len() {
            for &idx in &self.touched {
                let cell = idx as usize;
                let row = cell / GRID_COLS;
                let col = cell % GRID_COLS;
                if row < r0 || row > r1 || col < c0 || col > c1 {
                    continue;
                }
                let mut cur = self.cell_head[cell];
                while cur != NONE {
                    let entry = self.entries[cur as usize];
                    if target_rects_overlap(entry.rect, rect) {
                        return true;
                    }
                    cur = entry.next;
                }
            }
            return false;
        }
        for row in r0..=r1 {
            let row_base = row * GRID_COLS;
            for col in c0..=c1 {
                let mut cur = self.cell_head[row_base + col];
                while cur != NONE {
                    let entry = self.entries[cur as usize];
                    if target_rects_overlap(entry.rect, rect) {
                        return true;
                    }
                    cur = entry.next;
                }
            }
        }
        false
    }

    fn clear(&mut self) {
        for idx in self.touched.drain(..) {
            let cell = idx as usize;
            self.cell_head[cell] = NONE;
            self.cell_len[cell] = 0;
        }
        self.entries.clear();
        self.wide.clear();
        self.union = None;
        self.max_cell_len = 0;
    }
}

#[derive(Default)]
pub(crate) struct SpanHeldDraws {
    cmds: Option<Range<usize>>,
    has_non_plain_front: bool,
    front: FineGridLane,
    shapes: FineGridLane,
    glyphs: FineGridLane,
}

pub(super) struct SpanHeldCmds {
    pub(super) glyphs: Option<Range<usize>>,
    pub(super) behind: bool,
}

impl SpanHeldDraws {
    pub(super) fn clear(&mut self) {
        self.cmds = None;
        self.has_non_plain_front = false;
        self.front.clear();
        self.shapes.clear();
        self.glyphs.clear();
    }

    #[inline]
    pub(super) fn hold(&mut self, glyph_cmds: &mut Vec<GlyphDrawCmd>, cmds: Range<usize>) {
        let mut added_non_plain = false;
        for cmd in &glyph_cmds[cmds.clone()] {
            self.front.mark(cmd.bounds());
            added_non_plain |= !cmd.takes_shared_plain();
        }
        let start = match self.cmds.take() {
            Some(held) => held.start,
            None => cmds.start,
        };
        if added_non_plain {
            self.has_non_plain_front = true;
        } else if !self.has_non_plain_front && cmds.end == glyph_cmds.len() {
            GlyphDrawCmd::coalesce_shared_tail(glyph_cmds, start, cmds.start);
        }
        self.cmds = Some(start..glyph_cmds.len());
    }

    pub(super) fn hold_shapes(&mut self, reach: TargetRect) {
        self.shapes.mark(reach);
    }

    pub(super) fn hold_behind(&mut self, cmds: &[GlyphDrawCmd]) {
        for cmd in cmds {
            self.glyphs.mark(cmd.bounds());
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.front.is_empty() && self.shapes.is_empty() && self.glyphs.is_empty()
    }

    pub(super) fn has_behind(&self) -> bool {
        !self.shapes.is_empty() || !self.glyphs.is_empty()
    }

    fn full(&self) -> bool {
        self.front.is_dense() || self.shapes.is_dense() || self.glyphs.is_dense()
    }

    fn overlaps(&self, rect: TargetRect) -> bool {
        self.front.overlaps(rect) || self.shapes.overlaps(rect) || self.glyphs.overlaps(rect)
    }

    pub(super) fn place_shapes(&self, reach: Option<TargetRect>) -> ShapeLane {
        let Some(reach) = reach.filter(|reach| self.overlaps(*reach)) else {
            return ShapeLane::Chunk;
        };
        if self.full() || self.glyphs.overlaps(reach) {
            ShapeLane::Flush
        } else {
            ShapeLane::Behind(reach)
        }
    }

    #[inline]
    pub(super) fn place_glyphs(&self, cmds: &[GlyphDrawCmd]) -> GlyphLane {
        if self.full() {
            return GlyphLane::Flush;
        }
        let behind = cmds.iter().any(|cmd| {
            let rect = cmd.bounds();
            self.shapes.overlaps(rect) || self.glyphs.overlaps(rect)
        });
        match (behind, cmds.iter().all(GlyphDrawCmd::takes_shared_plain)) {
            (false, _) => GlyphLane::Front,
            (true, true) => GlyphLane::Behind,
            (true, false) => GlyphLane::Flush,
        }
    }

    pub(super) fn take(&mut self) -> SpanHeldCmds {
        let behind = self.has_behind();
        self.has_non_plain_front = false;
        self.front.clear();
        self.shapes.clear();
        self.glyphs.clear();
        SpanHeldCmds {
            glyphs: self.cmds.take(),
            behind,
        }
    }
}
