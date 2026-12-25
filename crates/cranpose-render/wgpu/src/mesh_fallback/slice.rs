// A slice of a path fill, which lies between two upright sides.

use cranpose_ui_graphics::{FRAGMENT_KIND_TRAPEZOID, ShapeRecordBody, ShapeRecordCurve};

use super::{
    placement::MeshPlacement,
    strips::{Corner, RESTART},
};

// The corners of a slice's side, from the top: the outer end of the upper
// edge, the two ends of the covered core and the outer end of the lower edge.
// Slices of one fill share their sides, so only these edges are feathered.
pub(super) const SIDE_CORNERS: usize = 4;
pub(super) const SLICE_CORNERS: usize = 2 * SIDE_CORNERS;

// The outermost corners of a slice, between which the others lie.
pub(super) const SLICE_ENDS: [usize; 4] = [0, 3, 4, 7];

// The left side's corners and the right side's in the order of a strip that
// covers the slice, from the upper edge to the lower. Corner 2 comes twice,
// which cuts the lower edge's band from the left of the slice to the right of
// the edge.
pub(super) const SLICE_STRIP: [u16; 10] = [0, 4, 1, 5, 2, 6, 2, 7, 3, RESTART];

// The same triangles, the core's first. Each begins with another of its
// corners, which decides how a gradient shows in what a clip leaves of it.
pub(super) const CUT_SLICE_STRIPS: [u16; 15] = [
    1, 2, 5, 6, RESTART, 0, 1, 4, 5, RESTART, 6, 7, 2, 3, RESTART,
];

pub(super) fn slice_corners(
    body: &ShapeRecordBody,
    curve: &ShapeRecordCurve,
    placement: &MeshPlacement,
    depth: f32,
) -> [Corner; SLICE_CORNERS] {
    let MeshPlacement { offset, scale, .. } = *placement;
    let [left, right] = [0, 1].map(|side| {
        let x = (curve.arc_normalized[side] + offset[0]) * scale;
        let [from, to] = [side, side + 2].map(|end| (body.arc_geometry[end] + offset[1]) * scale);
        (x, from.min(to), from.max(to))
    });
    let coverage = (left.2 - left.1).max(right.2 - right.1).min(1.0);
    std::array::from_fn(|corner| {
        let (x, high, low) = if corner < SIDE_CORNERS { left } else { right };
        let inset = ((low - high) * 0.5).min(0.5);
        let (y, coverage) = match corner % SIDE_CORNERS {
            0 => (high - 0.5, 0.0),
            1 => (high + inset, coverage),
            2 => (low - inset, coverage),
            _ => (low + 0.5, 0.0),
        };
        Corner {
            at: [x, y],
            coverage,
            depth,
        }
    })
}

// What the slices of one path fill have in common: its colour or brush, and the
// rect against which the brush resolves.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct PathFill {
    brush: u32,
    color: [f32; 4],
    rect: [f32; 4],
}

impl PathFill {
    // How many of the records at the start of `bodies` are slices of one fill.
    pub(super) fn slices(bodies: &[ShapeRecordBody], curves: &[ShapeRecordCurve]) -> usize {
        let mut fills = bodies
            .iter()
            .zip(curves)
            .map(|(body, curve)| Self::of(body, curve));
        match fills.next().flatten() {
            Some(first) => 1 + fills.take_while(|fill| *fill == Some(first)).count(),
            None => 0,
        }
    }

    fn of(body: &ShapeRecordBody, curve: &ShapeRecordCurve) -> Option<Self> {
        let kind = cranpose_ui_graphics::record_fragment_kind(body.flags);
        (kind == FRAGMENT_KIND_TRAPEZOID).then_some(Self {
            brush: body.brush,
            color: body.color,
            rect: curve.radii,
        })
    }
}
