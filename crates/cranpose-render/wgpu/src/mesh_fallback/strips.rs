// A record as triangle strips.

use bytemuck::{Pod, Zeroable};

use super::{
    placement::Point,
    rounded_ring::{CornerArcs, RoundedRect},
    slice::{SIDE_CORNERS, SLICE_CORNERS, SLICE_STRIP},
};

// The index that ends a triangle strip; the next index starts another.
pub(super) const RESTART: u16 = u16::MAX;

// A point of a record's outline with the share of the pixel the record covers
// there.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(super) struct Corner {
    pub(super) at: Point,
    pub(super) coverage: f32,
    // The depth of the record in its pass.
    pub(super) depth: f32,
}

// How the rings of a record join. They have as many corners as each other.
#[derive(Clone, Copy)]
pub(super) enum Rings {
    // The bands between them end at the last corner.
    Open,
    // The bands go on from the last corner to the first.
    Closed,
    // Closed, with the inside of the first ring covered.
    Filled,
}

// The corners of the record being laid out, ring after ring, and the strips
// between them.
#[derive(Default)]
pub(super) struct Strips {
    pub(super) corners: Vec<Corner>,
    // Indices into the corners, each strip ended by [`RESTART`].
    pub(super) indices: Vec<u16>,
    pub(super) rings: usize,
    // The depth of the record whose rings are laid out.
    pub(super) depth: f32,
    arcs: CornerArcs,
}

impl Strips {
    pub(super) fn clear(&mut self) {
        self.corners.clear();
        self.indices.clear();
        self.rings = 0;
    }

    // The fill, stroke and line paths share this loop at eleven call sites.
    #[inline(never)]
    pub(super) fn outline(&mut self, coverage: f32, edges: &RoundedRect, grow: f32) {
        let corner = Corner {
            at: [0.0; 2],
            coverage,
            depth: self.depth,
        };
        edges.outline(grow, corner, &mut self.arcs, &mut self.corners);
        self.rings += 1;
    }

    // Adds a slice of a path fill, which goes on from the corners of the one
    // before where that ends with its left side.
    pub(super) fn add_slice(&mut self, slice: &[Corner; SLICE_CORNERS]) {
        let (left, right) = slice.split_at(SIDE_CORNERS);
        // As bytes: 64 of them compare faster than 16 floats one by one.
        let before = self.corners.len().saturating_sub(SIDE_CORNERS);
        let [before, starts]: [&[u8]; 2] =
            [&self.corners[before..], left].map(bytemuck::cast_slice);
        if before != starts {
            self.corners.extend_from_slice(left);
        }
        let base = (self.corners.len() - SIDE_CORNERS) as u16;
        self.corners.extend_from_slice(right);
        // [`RESTART`] is the largest index, so it stays.
        self.indices
            .extend(SLICE_STRIP.map(|corner| base.saturating_add(corner)));
    }

    // Covers the bands between each ring and the next.
    pub(super) fn join(&mut self, rings: Rings) {
        let count = self.corners.len() / self.rings.max(1);
        if matches!(rings, Rings::Filled) {
            zigzag(&mut self.indices, 0, count);
        }
        let steps = count + usize::from(!matches!(rings, Rings::Open));
        for ring in 1..self.rings {
            let from = (ring - 1) * count;
            for step in 0..steps {
                let corner = from + if step == count { 0 } else { step };
                self.indices
                    .extend([corner as u16, (corner + count) as u16]);
            }
            self.indices.push(RESTART);
        }
    }
}

// Appends the strip that covers a convex polygon of the `count` points from
// `first`: from the first, across to the last, and on, inward from both ends.
pub(super) fn zigzag(indices: &mut Vec<u16>, first: usize, count: usize) {
    for step in 0..count {
        let point = if step % 2 == 0 {
            step / 2
        } else {
            count - 1 - step / 2
        };
        indices.push((first + point) as u16);
    }
    indices.push(RESTART);
}
