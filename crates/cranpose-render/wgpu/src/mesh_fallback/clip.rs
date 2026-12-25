// What a placement's clip rect leaves of a record.

use super::placement::Point;

// Where a record's points lie against a clip rect.
pub(super) enum ClipRelation {
    Inside,
    Crossing,
    Outside,
}

pub(super) fn clip_relation(points: &[Point], clip: [f32; 4]) -> ClipRelation {
    let (right, bottom) = (clip[0] + clip[2], clip[1] + clip[3]);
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
    if bounds[0] >= clip[0] && bounds[1] >= clip[1] && bounds[2] <= right && bounds[3] <= bottom {
        ClipRelation::Inside
    } else if bounds[2] < clip[0] || bounds[3] < clip[1] || bounds[0] > right || bounds[1] > bottom
    {
        ClipRelation::Outside
    } else {
        ClipRelation::Crossing
    }
}

// A ring point with the share of the pixel the shape covers there.
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub(super) at: Point,
    pub(super) coverage: f32,
}

// Clips `polygon` to `clip` (x, y, width and height), carrying each
// corner's coverage along the edges it cuts.
pub(super) fn clip_polygon(polygon: &mut Vec<Corner>, clip: [f32; 4]) {
    let edges: [(usize, f32, bool); 4] = [
        (0, clip[0], true),
        (0, clip[0] + clip[2], false),
        (1, clip[1], true),
        (1, clip[1] + clip[3], false),
    ];
    let mut output = Vec::with_capacity(polygon.len() + 4);
    for (axis, bound, low) in edges {
        output.clear();
        let inside = |corner: &Corner| {
            if low {
                corner.at[axis] >= bound
            } else {
                corner.at[axis] <= bound
            }
        };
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
        std::mem::swap(polygon, &mut output);
        if polygon.is_empty() {
            return;
        }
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
