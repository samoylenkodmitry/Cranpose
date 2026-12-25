// A slice of a path fill, which lies between two upright sides.

use cranpose_ui_graphics::{FRAGMENT_KIND_TRAPEZOID, ShapeRecordBody, ShapeRecordCurve};

use super::{
    builder::{Join, RESTART},
    clip::ClipRelation,
    placement::{MeshPlacement, Point},
    record::Record,
};

// The corners of a slice in the order of a strip that covers it, from the
// upper feathered edge to the lower: the left side's are 0 to 3, the right
// side's 4 to 7. Corner 2 comes twice, which cuts the lower edge's band from
// the left of the slice to the right of the edge.
const STRIP: [u16; 9] = [0, 4, 1, 5, 2, 6, 2, 7, 3];

// The corners of a slice's side.
const SIDE_CORNERS: u16 = 4;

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

// The right side of a slice, whose vertices were laid last.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct LaidSide {
    points: [Point; 4],
    coverage: f32,
    depth: f32,
    // The vertices laid up to it.
    vertices: usize,
}

// Slices of one fill share their sides: only the upper and lower edges are
// feathered.
pub(super) struct Slice {
    // Each side's points from the top: the outer end of the upper edge, the
    // two ends of the covered core and the outer end of the lower edge.
    sides: [[Point; 4]; 2],
    coverage: f32,
}

impl Slice {
    pub(super) fn of(
        body: &ShapeRecordBody,
        curve: &ShapeRecordCurve,
        placement: &MeshPlacement,
    ) -> Self {
        let MeshPlacement { offset, scale, .. } = *placement;
        let side = |side: usize| {
            let x = (curve.arc_normalized[side] + offset[0]) * scale;
            let ends = [side, side + 2].map(|end| (body.arc_geometry[end] + offset[1]) * scale);
            (x, ends[0].min(ends[1]), ends[0].max(ends[1]))
        };
        let sides = [side(0), side(1)];
        Self {
            sides: sides.map(|(x, high, low)| {
                let inset = ((low - high) * 0.5).min(0.5);
                [
                    [x, high - 0.5],
                    [x, high + inset],
                    [x, low - inset],
                    [x, low + 0.5],
                ]
            }),
            coverage: sides
                .into_iter()
                .fold(f32::NEG_INFINITY, |most, (_, high, low)| {
                    most.max(low - high)
                })
                .min(1.0),
        }
    }

    pub(super) fn lay(&self, record: &mut Record<'_, '_>) {
        match record
            .placement
            .cutting_clip()
            .map(|clip| ClipRelation::of_bounds(self.bounds(), clip))
        {
            None | Some(ClipRelation::Inside) => {
                self.lay_whole(record);
            }
            Some(ClipRelation::Crossing) => self.lay_clipped(record),
            Some(ClipRelation::Outside) => {}
        }
    }

    // Lays the slice from its left side to its right one. A slice begins where
    // its neighbour ends: it goes on from that side's vertices.
    fn lay_whole(&self, record: &mut Record<'_, '_>) {
        let coverage = self.coverage;
        let depth = record.vertices.depth;
        let [left, right] = self.sides;
        let Record {
            builder,
            vertices,
            side,
            ..
        } = record;
        let laid = |points, vertices| LaidSide {
            points,
            coverage,
            depth,
            vertices,
        };
        let shared = *side == Some(laid(left, builder.vertices.len()));
        builder.reserve(2 * usize::from(SIDE_CORNERS));
        if !shared {
            let left = vertices.side(left, coverage, &mut builder.translucent);
            builder.vertices.extend_from_slice(&left);
        } else if builder.next_index() == 0 {
            // The side lies in the chunk before.
            let from = builder.vertices.len() - left.len();
            builder.vertices.extend_from_within(from..);
        }
        let base = builder.next_index() - SIDE_CORNERS;
        let vertices = vertices.side(right, coverage, &mut builder.translucent);
        builder.vertices.extend_from_slice(&vertices);
        builder
            .indices
            .extend_from_slice(&STRIP.map(|corner| base + corner));
        builder.indices.push(RESTART);
        *side = Some(laid(right, builder.vertices.len()));
    }

    fn lay_clipped(&self, record: &mut Record<'_, '_>) {
        let [left, right] = &self.sides;
        let top_edge = record.ring(0.0, |points| points.extend([left[0], right[0]]));
        let core = record.ring(self.coverage, |points| {
            points.extend([left[1], right[1], right[2], left[2]]);
        });
        let core_bottom = record.ring(self.coverage, |points| points.extend([right[2], left[2]]));
        let bottom_edge = record.ring(0.0, |points| points.extend([right[3], left[3]]));
        record.commit(&[
            Join::Fan(core),
            Join::Strip(top_edge, core, false),
            Join::Strip(core_bottom, bottom_edge, false),
        ]);
    }

    // The left, top, right and bottom of the slice.
    fn bounds(&self) -> [f32; 4] {
        let [left, right] = &self.sides;
        [
            left[0][0].min(right[0][0]),
            left[0][1].min(right[0][1]),
            left[0][0].max(right[0][0]),
            left[3][1].max(right[3][1]),
        ]
    }
}
