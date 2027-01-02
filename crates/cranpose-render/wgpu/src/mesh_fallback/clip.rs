// What a placement's clip rect leaves of a record.

use cranpose_ui_graphics::whole;

use super::strips::Corner;

// The left, top, right and bottom of a clip rect, between whole pixels.
#[derive(Clone, Copy)]
pub(super) struct ClipRect([f32; 4]);

impl ClipRect {
    // A clip shows each pixel whose centre it holds, and one whose centre lies
    // on its edge. Cut between the pixels, a triangle keeps the same ones. The
    // target's first pixel starts at `start`, which a scaled surface puts
    // between whole numbers.
    pub(super) fn new([x, y, width, height]: [f32; 4], start: [f32; 2]) -> Self {
        let first = |edge: f32, start: f32| whole::ceil(edge - start - 0.5) + start;
        let end = |edge: f32, start: f32| whole::floor(edge - start + 0.5) + start;
        Self([
            first(x, start[0]),
            first(y, start[1]),
            end(x + width, start[0]),
            end(y + height, start[1]),
        ])
    }

    pub(super) fn holds(self, corners: &[Corner]) -> bool {
        corners
            .iter()
            .all(|corner| (0..4).all(|side| self.within(side, corner)))
    }

    // Whether it holds a rect given as its left, top, right and bottom.
    pub(super) fn holds_rect(self, [left, top, right, bottom]: [f32; 4]) -> bool {
        left >= self.0[0] && top >= self.0[1] && right <= self.0[2] && bottom <= self.0[3]
    }

    // Whether all of `corners` lie beyond one side.
    pub(super) fn misses(self, corners: &[Corner]) -> bool {
        (0..4).any(|side| !corners.iter().any(|corner| self.within(side, corner)))
    }

    fn within(self, side: usize, corner: &Corner) -> bool {
        let (at, bound) = (corner.at[side % 2], self.0[side]);
        if side < 2 { at >= bound } else { at <= bound }
    }

    // The convex polygon left of a triangle.
    pub(super) fn cut(self, triangle: [Corner; 3]) -> CutTriangle {
        let [mut from, mut left] = [CutTriangle::default(), CutTriangle::default()];
        for corner in triangle {
            from.push(corner);
        }
        let [mut from, mut left] = [&mut from, &mut left];
        for side in [0, 2, 1, 3] {
            from.keep(self, side, left);
            std::mem::swap(&mut from, &mut left);
        }
        *from
    }
}

// The corners at most that a clip rect leaves of a triangle: each of its
// sides adds one.
pub(super) const CUT_CORNERS: usize = 7;

#[derive(Clone, Copy, Default)]
pub(super) struct CutTriangle {
    corners: [Corner; CUT_CORNERS],
    count: usize,
}

impl CutTriangle {
    pub(super) fn corners(&self) -> &[Corner] {
        &self.corners[..self.count]
    }

    // Past the most corners there is no room: only rounding makes the outline
    // of a flat polygon cross a side more than twice.
    fn push(&mut self, corner: Corner) {
        if let Some(free) = self.corners.get_mut(self.count) {
            *free = corner;
            self.count += 1;
        }
    }

    // Leaves what lies within one `side` of `clip`. Each corner's coverage goes
    // along the edges that the side cuts.
    fn keep(&self, clip: ClipRect, side: usize, left: &mut Self) {
        let corners = self.corners();
        left.count = 0;
        for (index, current) in corners.iter().enumerate() {
            let next = corners.get(index + 1).unwrap_or(&corners[0]);
            if clip.within(side, current) != clip.within(side, next) {
                left.push(cross(*current, *next, side % 2, clip.0[side]));
            }
            if clip.within(side, next) {
                left.push(*next);
            }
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
        depth: a.depth,
    }
}
