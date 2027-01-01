// The slices of an open stroke that runs from left to right and turns at
// each point by one corner a side, as a chart's line does, found in one walk
// over its points. They are the slices that `ChainSlicer::slice_sides` cuts
// between the two edges of the same stroke.

use bytemuck::Zeroable;

use crate::{
    Point, SliceSide, Stroke,
    path_fill::{MAX_EDGES, TOLERANCE},
    slice_side::side_at,
    stroke_outline::{Segment, Turn, cap_offset},
};

// Lays the sides of the stroke's slices at the end of `sides`. `None` for a stroke
// that these slices do not cover: one that turns back left, takes a corner of
// several points, or turns so sharply for its width that one edge reaches past
// the next corner of the other.
//
// Out of line: inlined, its loop loses registers to the code around the call.
#[inline(never)]
pub(crate) fn slice_polyline(
    points: &[Point],
    stroke: Stroke,
    sides: &mut Vec<SliceSide>,
) -> Option<()> {
    let half = stroke.half_width();
    let &[start, second, ref rest @ ..] = points else {
        return None;
    };
    // The stroke's two edges have as many points each. A stroke wider than the
    // tolerance holds a fill all along.
    if points.len() > MAX_EDGES / 2 || start.x >= second.x || half <= TOLERANCE {
        return None;
    }
    // One side at the left end, two for each segment and one at the right end.
    let from = sides.len();
    sides.resize(from + 2 * points.len(), SliceSide::zeroed());
    let (first, others) = sides[from..].split_first_mut()?;
    let (pairs, [last]) = others.as_chunks_mut::<2>() else {
        return None;
    };
    let mut pairs = pairs.iter_mut();

    let mut segment = Segment::between(start, second, half);
    let mut near = Ends::around(
        cap_offset(start, segment.tangent, -1.0, stroke.cap, half),
        segment.across,
    );
    let leftmost = if near.top.x < near.bottom.x {
        near.top
    } else {
        near.bottom
    };
    *first = near.outer_side(leftmost);
    let mut upright = near.stand_upright();
    for (&end, laid) in rest.iter().zip(&mut pairs) {
        let next = Segment::between(segment.end, end, half);
        let turn = Turn::between(&segment, &next, half);
        let far = Ends::around(segment.end, turn.single_corner(&next, stroke.join)?);
        near.lay_to(far, laid)?;
        upright |= far.stand_upright();
        (near, segment) = (far, next);
    }
    let far = Ends::around(
        cap_offset(segment.end, segment.tangent, 1.0, stroke.cap, half),
        segment.across,
    );
    near.lay_to(far, pairs.next()?)?;
    upright |= far.stand_upright();
    let rightmost = if far.bottom.x < far.top.x {
        far.top
    } else {
        far.bottom
    };
    *last = far.outer_side(rightmost);

    if upright {
        let kept = join_meeting(&mut sides[from..]);
        sides.truncate(from + kept);
    }
    let laid = &mut sides[from..];
    laid.first_mut()?.word = SliceSide::OPENS_LEFT;
    let [.., before, last] = laid else {
        return None;
    };
    before.word |= SliceSide::OPENS_RIGHT;
    last.word = SliceSide::ENDS;
    Some(())
}

// Leaves one of two sides that meet, as they do where a corner stands upright.
// Gives how many are left at the front of `sides`.
fn join_meeting(sides: &mut [SliceSide]) -> usize {
    let mut last = 0;
    for next in 1..sides.len() {
        if !sides[last].meets(sides[next]) {
            last += 1;
            sides[last] = sides[next];
        }
    }
    last + 1
}

// Where the upper and the lower edge of a stroke that runs right turn at one
// of its points.
#[derive(Clone, Copy)]
struct Ends {
    top: Point,
    bottom: Point,
}

impl Ends {
    #[inline]
    fn around(point: Point, across: Point) -> Self {
        Self {
            top: point - across,
            bottom: Point::new(point.x + across.x, point.y + across.y),
        }
    }

    #[inline]
    fn stand_upright(self) -> bool {
        self.top.x.to_bits() == self.bottom.x.to_bits()
    }

    // The side at an end of the stroke: the `corner` that reaches out of it, or
    // the whole end when that stands upright.
    fn outer_side(self, corner: Point) -> SliceSide {
        if self.stand_upright() {
            side_at([self.top.x, self.top.y, self.bottom.y])
        } else {
            side_at([corner.x, corner.y, corner.y])
        }
    }

    // Lays the two sides between this turn and the next one, `far`: at the
    // corner here further right and at the corner there further left. `None`
    // when they do not follow each other.
    #[inline]
    fn lay_to(self, far: Self, laid: &mut [SliceSide; 2]) -> Option<()> {
        let (top, bottom) = ([self.top, far.top], [self.bottom, far.bottom]);
        let near_side = if self.top.x < self.bottom.x {
            let x = self.bottom.x;
            [x, y_on(top, x), self.bottom.y]
        } else if self.stand_upright() {
            [self.top.x, self.top.y, self.bottom.y]
        } else {
            let x = self.top.x;
            [x, self.top.y, y_on(bottom, x)]
        };
        let far_side = if far.top.x < far.bottom.x {
            let x = far.top.x;
            [x, far.top.y, y_on(bottom, x)]
        } else if far.stand_upright() {
            [far.top.x, far.top.y, far.bottom.y]
        } else {
            let x = far.bottom.x;
            [x, y_on(top, x), far.bottom.y]
        };
        *laid = [near_side, far_side].map(side_at);
        (near_side[0] < far_side[0]).then_some(())
    }
}

// The y at `x` of the line from `from` to `to`.
#[inline]
fn y_on([from, to]: [Point; 2], x: f32) -> f32 {
    from.y + (x - from.x) * (to.y - from.y) / (to.x - from.x)
}
