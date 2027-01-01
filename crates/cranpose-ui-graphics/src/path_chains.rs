// The slices of a fill that each upright line crosses at most twice, as a
// chart's area, a convex shape or the stroke of a curve is: its outline is two
// chains of points from the left end to the right, which one walk takes
// together with no sorting. They are the slices that the sweep over all of a
// path's edges makes of the same outline.

use std::slice::ArrayWindows;

use crate::{
    Point, SliceSide,
    float::finite_points,
    path_fill::{Crossing, Edge, MAX_EDGES, MAX_SLICES, TOLERANCE, ordered_pair},
    slice_side::side_at,
};

// What slicing an outline as two chains came to.
pub(crate) enum ChainSlicing {
    Sliced,
    // The outline is two chains, but the sweep would not slice it either.
    Unsliceable,
    // A chain turns back left, or an upright edge stands inside it.
    NotChains,
}

// Slices outlines as two chains. The buffers hold the chains that the outline
// does not hold from left to right in one piece, and keep their room from one
// outline to the next.
#[derive(Debug)]
pub(crate) struct ChainSlicer {
    first: Vec<Point>,
    second: Vec<Point>,
}

impl ChainSlicer {
    pub(crate) const fn new() -> Self {
        Self {
            first: Vec::new(),
            second: Vec::new(),
        }
    }

    // Cuts the closed contour `points` into slices, along its two ways from its
    // leftmost vertex to its rightmost, and lays their sides out in `sides`.
    pub(crate) fn slice_contour(
        &mut self,
        points: &[Point],
        leftmost: usize,
        rightmost: usize,
        sides: &mut Vec<SliceSide>,
    ) -> ChainSlicing {
        self.second.clear();
        let first = if leftmost < rightmost {
            self.second.extend(points[..=leftmost].iter().rev());
            self.second.extend(points[rightmost..].iter().rev());
            Chain::whole(&points[leftmost..=rightmost])
        } else {
            self.second
                .extend(points[rightmost..=leftmost].iter().rev());
            let rest = &points[leftmost..];
            if rightmost == 0 {
                Chain::closing(rest, points[0])
            } else {
                self.first.clear();
                self.first.extend_from_slice(rest);
                self.first.extend_from_slice(&points[..=rightmost]);
                Chain::whole(&self.first)
            }
        };
        slice_chains(first, Chain::whole(&self.second), sides)
    }

    // Cuts an open stroke into slices, whose two edges run the same way and
    // whose ends are straight, and lays the slices' sides out in `sides`.
    pub(crate) fn slice_sides(
        &mut self,
        a: &[Point],
        b: &[Point],
        sides: &mut Vec<SliceSide>,
    ) -> ChainSlicing {
        let (&[a_start, .., a_end], &[b_start, .., b_end]) = (a, b) else {
            return ChainSlicing::NotChains;
        };
        if !(finite_points(a) && finite_points(b)) {
            return ChainSlicing::Unsliceable;
        }
        if a_start.x < a_end.x && b_start.x < b_end.x {
            slice_chains(
                Chain::side(a, [a_start, a_end], [b_start, b_end]),
                Chain::side(b, [b_start, b_end], [a_start, a_end]),
                sides,
            )
        } else if a_start.x > a_end.x && b_start.x > b_end.x {
            for (buffer, side) in [(&mut self.first, a), (&mut self.second, b)] {
                buffer.clear();
                buffer.extend(side.iter().rev());
            }
            slice_chains(
                Chain::side(&self.first, [a_end, a_start], [b_end, b_start]),
                Chain::side(&self.second, [b_end, b_start], [a_end, a_start]),
                sides,
            )
        } else {
            ChainSlicing::NotChains
        }
    }
}

// One chain: `points` from left to right, after the edge `before` and in front
// of the edge `after`.
#[derive(Clone, Copy)]
struct Chain<'a> {
    before: Option<[Point; 2]>,
    points: &'a [Point],
    after: Option<[Point; 2]>,
}

impl<'a> Chain<'a> {
    fn whole(points: &'a [Point]) -> Self {
        Self {
            before: None,
            points,
            after: None,
        }
    }

    // The chain `points` of a contour whose closing edge leads to its right end,
    // `start`, where the contour starts.
    fn closing(points: &'a [Point], start: Point) -> Self {
        Self {
            before: None,
            points,
            after: points
                .last()
                .filter(|end| end.x < start.x)
                .map(|end| [*end, start]),
        }
    }

    // The side `points` of a stroke, whose ends are `own`, and the straight end
    // of the stroke where the `other` side reaches past it.
    fn side(points: &'a [Point], own: [Point; 2], other: [Point; 2]) -> Self {
        Self {
            before: (other[0].x < own[0].x).then_some([other[0], own[0]]),
            points,
            after: (own[1].x < other[1].x).then_some([own[1], other[1]]),
        }
    }

    fn len(&self) -> usize {
        self.points.len() + usize::from(self.before.is_some()) + usize::from(self.after.is_some())
    }

    // The chain without the upright edges at its ends, when the rest nowhere
    // turns back left and holds no upright edge.
    fn left_to_right(mut self) -> Option<Self> {
        let upright = |pair: &&[Point]| pair[1].x - pair[0].x == 0.0;
        if self.before.is_none() {
            let trimmed = self.points.windows(2).take_while(upright).count();
            self.points = &self.points[trimmed..];
        }
        if self.after.is_none() {
            let trimmed = self.points.windows(2).rev().take_while(upright).count();
            self.points = &self.points[..self.points.len() - trimmed];
        }
        let rises = self
            .points
            .windows(2)
            .fold(true, |rises, pair| rises & (pair[0].x < pair[1].x));
        (rises || self.nowhere_back_or_upright()).then_some(self)
    }

    // Whether the chain nowhere turns back left, and nowhere leaves a point
    // upright by more than the tolerance before it goes on.
    #[cold]
    fn nowhere_back_or_upright(&self) -> bool {
        let mut foot = self.points.first().map_or(0.0, |point| point.y);
        let mut stood = false;
        for pair in self.points.windows(2) {
            if pair[0].x > pair[1].x {
                return false;
            }
            if pair[0].x < pair[1].x {
                if stood {
                    return false;
                }
                foot = pair[1].y;
            } else if (pair[1].y - foot).abs() > TOLERANCE {
                stood = true;
            }
        }
        !(stood && self.after.is_some())
    }
}

// Cuts the fill between two chains into slices, and lays their sides out in
// `sides` from left to right.
fn slice_chains(first: Chain<'_>, second: Chain<'_>, sides: &mut Vec<SliceSide>) -> ChainSlicing {
    let from = sides.len();
    let (Some(first), Some(second)) = (first.left_to_right(), second.left_to_right()) else {
        return ChainSlicing::NotChains;
    };
    let points = first.len() + second.len();
    if points - 2 > MAX_EDGES {
        return ChainSlicing::Unsliceable;
    }
    sides.reserve(points);
    slice_between(&first, &second, sides);
    let ends = |side: &&SliceSide| side.word & SliceSide::ENDS != 0;
    let laid = &sides[from..];
    if laid.len() > MAX_SLICES && laid.len() - laid.iter().filter(ends).count() > MAX_SLICES {
        ChainSlicing::Unsliceable
    } else {
        ChainSlicing::Sliced
    }
}

// One chain as the walk goes along it.
struct Walk<'a> {
    // The edge that the walk is on, from left to right and not upright.
    edge: &'a [Point; 2],
    rest: ArrayWindows<'a, Point, 2>,
    // The chain's edge past `rest`.
    after: Option<&'a [Point; 2]>,
    // Its y where the next slice starts.
    y: f32,
}

impl<'a> Walk<'a> {
    // Along `chain`, whose first edge is not upright.
    #[inline]
    fn along(chain: &'a Chain<'a>) -> Option<Self> {
        let mut rest = chain.points.array_windows();
        let mut after = chain.after.as_ref();
        let edge = chain
            .before
            .as_ref()
            .or_else(|| rest.next())
            .or_else(|| after.take())?;
        let y = edge[0].y;
        Some(Self {
            edge,
            rest,
            after,
            y,
        })
    }

    // Goes on to the next edge when a slice ended at `x`, where this one ends.
    // False at the chain's right end.
    #[inline]
    fn pass(&mut self, x: f32) -> bool {
        x < self.edge[1].x || self.advance()
    }

    #[inline]
    fn advance(&mut self) -> bool {
        let next = self.rest.find(|edge| edge[0].x < edge[1].x);
        let Some(edge) = next.or_else(|| self.after.take()) else {
            return false;
        };
        self.edge = edge;
        self.y = edge[0].y;
        true
    }

    fn edge(&self) -> Edge {
        Edge::new(self.edge[0], self.edge[1], 0)
    }
}

// The y of an edge at the right side `x` of a slice, which lies on the edge:
// what `Edge::y_at` finds there, with fewer comparisons.
#[inline]
fn y_at_end([from, to]: &[Point; 2], x: f32) -> f32 {
    if to.x <= x {
        to.y
    } else if from.y.to_bits() == to.y.to_bits() {
        from.y
    } else {
        from.y + (x - from.x) * (to.y - from.y) / (to.x - from.x)
    }
}

// Whether the upper of two edges, given by their y at the left and at the right
// side of a slice, lies above the lower one all along it.
#[inline]
fn stay_apart(at_left: [f32; 2], at_right: [f32; 2]) -> bool {
    at_left[0] + TOLERANCE < at_left[1] && at_right[0] <= at_right[1] + TOLERANCE
}

// Lays the right sides of the slices that end at the points of one chain where
// the other's edge goes on, from the side laid last at `left`, as long as
// `upper` stays above `lower`. Gives the x of the side laid last.
fn slice_apart(
    upper: &mut Walk<'_>,
    lower: &mut Walk<'_>,
    left: f32,
    sides: &mut Vec<SliceSide>,
) -> f32 {
    let mut right = left;
    loop {
        let from = right;
        right = if upper.edge[1].x < lower.edge[1].x {
            slice_along(upper, lower, from, |along, across| [along, across], sides)
        } else {
            slice_along(lower, upper, from, |along, across| [across, along], sides)
        };
        if right <= from {
            return right;
        }
    }
}

// Lays the right sides of the slices that end at the points of `along` ahead of
// the right end of the edge that `across` is on, as the points of a chart's
// line lie over its base. `order` puts the y of the upper chain first.
#[inline]
fn slice_along(
    along: &mut Walk<'_>,
    across: &mut Walk<'_>,
    mut left: f32,
    order: impl Fn(f32, f32) -> [f32; 2],
    sides: &mut Vec<SliceSide>,
) -> f32 {
    let edge = *across.edge;
    let mut at_left = [along.y, across.y];
    loop {
        let to = along.edge[1];
        if to.x >= edge[1].x {
            break;
        }
        let at_right = [to.y, y_at_end(&edge, to.x)];
        let [top, bottom] = order(at_right[0], at_right[1]);
        if !stay_apart(order(at_left[0], at_left[1]), [top, bottom]) {
            break;
        }
        sides.push(side_at([to.x, top, bottom]));
        (left, at_left) = (to.x, at_right);
        if !along.advance() {
            break;
        }
        at_left[0] = along.y;
    }
    (along.y, across.y) = (at_left[0], at_left[1]);
    left
}

// Where the next slice starts.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    // Where no slice ended: its left side is open.
    Open,
    // Where a slice ended, whose right side may have other ends.
    AfterSlice,
    // At the side laid last.
    AtLastSide,
}

// Cuts the fill between `first` and `second`, which start at one x and end at
// one x, at every point of either and where they cross.
fn slice_between(first: &Chain<'_>, second: &Chain<'_>, sides: &mut Vec<SliceSide>) {
    // A slice lays two sides at most.
    let most = sides.len() + 2 * MAX_SLICES;
    let (Some(mut upper), Some(mut lower)) = (Walk::along(first), Walk::along(second)) else {
        return;
    };
    let mut left = upper.edge[0].x;
    let mut start = Start::Open;
    loop {
        let (upper_end, lower_end) = (upper.edge[1].x, lower.edge[1].x);
        let right = if upper_end < lower_end {
            upper_end
        } else {
            lower_end
        };
        let upper_y = y_at_end(upper.edge, right);
        let lower_y = y_at_end(lower.edge, right);
        if stay_apart([upper.y, lower.y], [upper_y, lower_y]) {
            if start != Start::AtLastSide {
                lay_start(sides, [left, upper.y, lower.y], start);
            }
            sides.push(side_at([right, upper_y, lower_y]));
            start = Start::AtLastSide;
            (left, upper.y, lower.y) = (right, upper_y, lower_y);
            if !upper.pass(left) || !lower.pass(left) {
                break;
            }
            left = slice_apart(&mut upper, &mut lower, left, sides);
            continue;
        }
        let (top, bottom, cut) = ordered_pair(
            Crossing::new(upper.edge(), upper.y, upper_y),
            Crossing::new(lower.edge(), lower.y, lower_y),
            left,
            right,
        );
        let (top, bottom, right) = (top.sides(), bottom.sides(), cut.unwrap_or(right));
        if top == bottom {
            close(sides, start);
            start = Start::Open;
        } else {
            lay_start(sides, [left, top[0], bottom[0]], start);
            sides.push(side_at([right, top[1], bottom[1]]));
            start = Start::AfterSlice;
        }
        (left, upper.y, lower.y) = (right, upper_y, lower_y);
        if cut.is_some() {
            upper.y = upper.edge().y_at(right);
            lower.y = lower.edge().y_at(right);
            if sides.len() > most {
                return;
            }
            continue;
        }
        // The slices that follow most often keep the order of this end.
        if lower_y < upper_y {
            std::mem::swap(&mut upper, &mut lower);
        }
        if !upper.pass(left) || !lower.pass(left) {
            break;
        }
    }
    close(sides, start);
}

// Lays the left side of a slice that starts at `ends`, unless it is the side
// laid last.
fn lay_start(sides: &mut Vec<SliceSide>, ends: [f32; 3], start: Start) {
    let mut near = side_at(ends);
    if start == Start::Open {
        near.word = SliceSide::OPENS_LEFT;
    } else if let Some(last) = sides.last_mut() {
        if last.meets(near) {
            return;
        }
        last.word = SliceSide::ENDS;
    }
    sides.push(near);
}

// Ends the slices at the side laid last, whose right side is open, unless none
// ends there.
fn close(sides: &mut [SliceSide], start: Start) {
    if start != Start::Open
        && let [.., near, far] = sides
    {
        near.word |= SliceSide::OPENS_RIGHT;
        far.word = SliceSide::ENDS;
    }
}
