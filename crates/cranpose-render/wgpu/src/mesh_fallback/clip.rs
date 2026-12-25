// What a placement's clip rect leaves of a record.

use super::placement::Point;

// Where a record's points lie against a clip rect.
pub(super) enum ClipRelation {
    Inside,
    Crossing,
    Outside,
}

impl ClipRelation {
    pub(super) fn of_points(points: &[Point], clip: [f32; 4]) -> Self {
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for at in points {
            bounds = [
                bounds[0].min(at[0]),
                bounds[1].min(at[1]),
                bounds[2].max(at[0]),
                bounds[3].max(at[1]),
            ];
        }
        Self::of_bounds(bounds, clip)
    }

    // `bounds` are the points' left, top, right and bottom.
    pub(super) fn of_bounds(bounds: [f32; 4], clip: [f32; 4]) -> Self {
        let (right, bottom) = (clip[0] + clip[2], clip[1] + clip[3]);
        if bounds[0] >= clip[0] && bounds[1] >= clip[1] && bounds[2] <= right && bounds[3] <= bottom
        {
            Self::Inside
        } else if bounds[2] < clip[0]
            || bounds[3] < clip[1]
            || bounds[0] > right
            || bounds[1] > bottom
        {
            Self::Outside
        } else {
            Self::Crossing
        }
    }
}

// The sides of a clip rect that a point lies beyond, one bit each: none for a
// point inside. Points with a bit in common lie beyond the same side.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Beyond(u8);

impl Beyond {
    pub(super) fn of(at: Point, clip: [f32; 4]) -> Self {
        Self(
            u8::from(at[0] < clip[0])
                | u8::from(at[0] > clip[0] + clip[2]) << 1
                | u8::from(at[1] < clip[1]) << 2
                | u8::from(at[1] > clip[1] + clip[3]) << 3,
        )
    }

    // Whether the point lies beyond the side `side`: left, right, top, bottom.
    fn side(self, side: usize) -> bool {
        self.0 & 1 << side != 0
    }

    // Where a triangle of points with these sides lies.
    pub(super) fn triangle([a, b, c]: [Self; 3]) -> ClipRelation {
        if a.0 | b.0 | c.0 == 0 {
            ClipRelation::Inside
        } else if a.0 & b.0 & c.0 == 0 {
            ClipRelation::Crossing
        } else {
            ClipRelation::Outside
        }
    }
}

// A ring point with the share of the pixel the shape covers there.
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub(super) at: Point,
    pub(super) coverage: f32,
}

// The corners at most that a clip rect leaves of a triangle: each of its
// sides adds one.
pub(super) const CUT_CORNERS: usize = 7;

// The triangle being cut, and what the next side of the clip leaves of it.
#[derive(Default)]
pub(super) struct TriangleCutter {
    polygon: Vec<Corner>,
    output: Vec<Corner>,
}

impl TriangleCutter {
    // The convex polygon that `clip` leaves of the triangle `corners`.
    pub(super) fn cut(&mut self, corners: [Corner; 3], clip: [f32; 4]) -> &[Corner] {
        self.polygon.clear();
        self.polygon.extend_from_slice(&corners);
        let crossed = corners.map(|corner| Beyond::of(corner.at, clip));
        for side in 0..4 {
            if crossed.iter().any(|beyond| beyond.side(side)) {
                self.cut_side(clip, side);
            } else {
                // The cut of a side starts the polygon at its next corner,
                // and so does this: the strip begins there.
                self.polygon.rotate_left(1);
            }
            if self.polygon.is_empty() {
                break;
            }
        }
        &self.polygon
    }

    // Cuts the polygon to one side of `clip`, and carries each corner's
    // coverage along the edges it cuts.
    fn cut_side(&mut self, clip: [f32; 4], side: usize) {
        let axis = side / 2;
        let low = side.is_multiple_of(2);
        let bound = if low {
            clip[axis]
        } else {
            clip[axis] + clip[axis + 2]
        };
        let inside = |corner: &Corner| {
            if low {
                corner.at[axis] >= bound
            } else {
                corner.at[axis] <= bound
            }
        };
        let Self { polygon, output } = self;
        output.clear();
        for index in 0..polygon.len() {
            let current = polygon[index];
            let next = polygon[(index + 1) % polygon.len()];
            match (inside(&current), inside(&next)) {
                (true, true) => output.push(next),
                (true, false) => output.push(cross(current, next, axis, bound)),
                (false, true) => {
                    output.push(cross(current, next, axis, bound));
                    output.push(next);
                }
                (false, false) => {}
            }
        }
        std::mem::swap(polygon, output);
    }
}

// Where the edge from `a` to `b` crosses `bound` on `axis`.
fn cross(a: Corner, b: Corner, axis: usize, bound: f32) -> Corner {
    let span = b.at[axis] - a.at[axis];
    let t = if span.abs() > f32::EPSILON {
        (bound - a.at[axis]) / span
    } else {
        0.0
    };
    Corner {
        at: [
            a.at[0] + (b.at[0] - a.at[0]) * t,
            a.at[1] + (b.at[1] - a.at[1]) * t,
        ],
        coverage: a.coverage + (b.coverage - a.coverage) * t,
    }
}
