// The slices of a fill that each upright line crosses at most twice, as a
// chart's area, a convex shape or the stroke of a curve is: its outline is two
// chains of points from the left end to the right, which one walk takes
// together with no sorting. They are the slices that the sweep over all of a
// path's edges makes of the same outline.

use std::slice::ArrayWindows;

use crate::{
    Point, Trapezoid,
    path_fill::{Crossing, Edge, MAX_EDGES, MAX_SLICES, TOLERANCE, ordered_pair},
};

// What slicing an outline as two chains came to.
pub(crate) enum ChainSlicing {
    Sliced,
    // The outline is two chains, but the sweep would not slice it either.
    Unsliceable,
    // A chain turns back left, or an upright edge stands inside it.
    NotChains,
}

// The two chains of one outline, each from its left end to its right. The
// buffers keep their room from one outline to the next.
#[derive(Debug)]
pub(crate) struct Chains {
    first: Vec<Point>,
    second: Vec<Point>,
}

impl Chains {
    pub(crate) const fn new() -> Self {
        Self {
            first: Vec::new(),
            second: Vec::new(),
        }
    }

    // Takes the chains of the closed contour `points`, from its leftmost
    // vertex to its rightmost, one each way round.
    pub(crate) fn take_contour(&mut self, points: &[Point], leftmost: usize, rightmost: usize) {
        self.first.clear();
        self.second.clear();
        if leftmost < rightmost {
            self.first.extend_from_slice(&points[leftmost..=rightmost]);
            self.second.extend(points[..=leftmost].iter().rev());
            self.second.extend(points[rightmost..].iter().rev());
        } else {
            self.first.extend_from_slice(&points[leftmost..]);
            self.first.extend_from_slice(&points[..=rightmost]);
            self.second
                .extend(points[rightmost..=leftmost].iter().rev());
        }
    }

    // Takes the two sides of an open stroke, which run the same way, each with
    // the stroke's straight ends where they reach past its own. False when the
    // sides do not run from one end to the other alike.
    pub(crate) fn take_sides(&mut self, a: &[Point], b: &[Point]) -> bool {
        let (&[a_start, .., a_end], &[b_start, .., b_end]) = (a, b) else {
            return false;
        };
        let to_right = a_start.x < a_end.x && b_start.x < b_end.x;
        if !to_right && !(a_start.x > a_end.x && b_start.x > b_end.x) {
            return false;
        }
        let (a_ends, b_ends) = if to_right {
            ([a_start, a_end], [b_start, b_end])
        } else {
            ([a_end, a_start], [b_end, b_start])
        };
        take_side(&mut self.first, (a, to_right), a_ends, b_ends);
        take_side(&mut self.second, (b, to_right), b_ends, a_ends);
        all_finite(a) && all_finite(b)
    }

    // Cuts the fill between the chains into `slices`, from left to right.
    pub(crate) fn slice(&self, slices: &mut Vec<Trapezoid>) -> ChainSlicing {
        slices.clear();
        let (Some(first), Some(second)) = (left_to_right(&self.first), left_to_right(&self.second))
        else {
            return ChainSlicing::NotChains;
        };
        if first.len() + second.len() - 2 > MAX_EDGES {
            return ChainSlicing::Unsliceable;
        }
        slice_between(first, second, slices);
        if slices.len() > MAX_SLICES {
            ChainSlicing::Unsliceable
        } else {
            ChainSlicing::Sliced
        }
    }
}

// Puts `side`, whose ends are `own`, into `chain` from left to right, and
// before and after it the ends of the other side that lie past its own.
fn take_side(
    chain: &mut Vec<Point>,
    (side, to_right): (&[Point], bool),
    own: [Point; 2],
    other: [Point; 2],
) {
    chain.clear();
    chain.extend((other[0].x < own[0].x).then_some(other[0]));
    if to_right {
        chain.extend_from_slice(side);
    } else {
        chain.extend(side.iter().rev());
    }
    chain.extend((own[1].x < other[1].x).then_some(other[1]));
}

// Whether every coordinate is finite, with no branch for a point.
fn all_finite(points: &[Point]) -> bool {
    points.iter().fold(true, |finite, point| {
        finite & point.x.is_finite() & point.y.is_finite()
    })
}

// `chain` without the upright edges at its ends, when the rest runs from left
// to right with no upright edge inside.
fn left_to_right(chain: &[Point]) -> Option<&[Point]> {
    let upright = |pair: &&[Point]| pair[0].x == pair[1].x;
    let start = chain.windows(2).take_while(upright).count();
    let end = chain.len() - chain.windows(2).rev().take_while(upright).count();
    let chain = chain.get(start..end)?;
    let (mut turns_back, mut stands) = (false, false);
    for pair in chain.windows(2) {
        turns_back |= pair[0].x > pair[1].x;
        stands |= pair[0].x == pair[1].x;
    }
    (!turns_back && !(stands && stands_upright(chain))).then_some(chain)
}

// Whether `chain`, which nowhere turns back left, leaves a point upright by
// more than the tolerance before it goes on.
fn stands_upright(chain: &[Point]) -> bool {
    let mut foot = chain.first().map_or(0.0, |point| point.y);
    let mut stood = false;
    for pair in chain.windows(2) {
        if pair[0].x < pair[1].x {
            if stood {
                return true;
            }
            foot = pair[1].y;
        } else if (pair[1].y - foot).abs() > TOLERANCE {
            stood = true;
        }
    }
    false
}

// One chain as the walk goes along it.
struct Walk<'a> {
    // The edge that the walk is on, from left to right and not upright.
    edge: &'a [Point; 2],
    rest: ArrayWindows<'a, Point, 2>,
    // Its y where the next slice starts.
    y: f32,
}

impl<'a> Walk<'a> {
    #[inline]
    fn along(chain: &'a [Point]) -> Option<Self> {
        let mut rest = chain.array_windows();
        let edge = rest.next()?;
        let y = edge[0].y;
        let mut walk = Self { edge, rest, y };
        (edge[0].x < edge[1].x || walk.advance()).then_some(walk)
    }

    // Goes on to the next edge when a slice ended at `x`, where this one ends.
    // False at the chain's right end.
    #[inline]
    fn pass(&mut self, x: f32) -> bool {
        x < self.edge[1].x || self.advance()
    }

    #[inline]
    fn advance(&mut self) -> bool {
        for edge in self.rest.by_ref() {
            if edge[0].x < edge[1].x {
                self.edge = edge;
                self.y = edge[0].y;
                return true;
            }
        }
        false
    }

    // Its y at the right side `x` of a slice, which lies on the edge: what
    // `Edge::y_at` finds there, with fewer comparisons.
    #[inline]
    fn y_at_end(&self, x: f32) -> f32 {
        let [from, to] = self.edge;
        if to.x <= x {
            to.y
        } else if from.y.to_bits() == to.y.to_bits() {
            from.y
        } else {
            from.y + (x - from.x) * (to.y - from.y) / (to.x - from.x)
        }
    }

    fn edge(&self) -> Edge {
        Edge::new(self.edge[0], self.edge[1], 0)
    }
}

// Cuts the fill between `first` and `second`, which start at one x and end at
// one x, at every point of either and where they cross.
fn slice_between(first: &[Point], second: &[Point], slices: &mut Vec<Trapezoid>) {
    slices.reserve(first.len() + second.len());
    let (Some(mut upper), Some(mut lower)) = (Walk::along(first), Walk::along(second)) else {
        return;
    };
    let mut left = upper.edge[0].x;
    // Whether the next slice starts where no slice ended.
    let mut open = true;
    loop {
        let (upper_end, lower_end) = (upper.edge[1].x, lower.edge[1].x);
        let right = if upper_end < lower_end {
            upper_end
        } else {
            lower_end
        };
        let upper_y = upper.y_at_end(right);
        let lower_y = lower.y_at_end(right);
        if upper.y + TOLERANCE < lower.y && upper_y <= lower_y + TOLERANCE {
            slices.push(Trapezoid {
                left,
                right,
                top: [upper.y, upper_y],
                bottom: [lower.y, lower_y],
                open_left: open,
                open_right: false,
            });
            open = false;
            (left, upper.y, lower.y) = (right, upper_y, lower_y);
        } else {
            let (top, bottom, cut) = ordered_pair(
                Crossing::new(upper.edge(), upper.y, upper_y),
                Crossing::new(lower.edge(), lower.y, lower_y),
                left,
                right,
            );
            let (top, bottom, right) = (top.sides(), bottom.sides(), cut.unwrap_or(right));
            if top == bottom {
                close(slices, &mut open);
            } else {
                slices.push(Trapezoid {
                    left,
                    right,
                    top,
                    bottom,
                    open_left: open,
                    open_right: false,
                });
                open = false;
            }
            (left, upper.y, lower.y) = (right, upper_y, lower_y);
            if cut.is_some() {
                upper.y = upper.edge().y_at(right);
                lower.y = lower.edge().y_at(right);
                if slices.len() > MAX_SLICES {
                    return;
                }
                continue;
            }
            // The slices that follow most often keep the order of this end.
            if lower_y < upper_y {
                std::mem::swap(&mut upper, &mut lower);
            }
        }
        if !upper.pass(left) || !lower.pass(left) {
            break;
        }
    }
    close(slices, &mut open);
}

// Opens the right side of the last slice when no slice goes on from it.
fn close(slices: &mut [Trapezoid], open: &mut bool) {
    if !std::mem::replace(open, true)
        && let Some(last) = slices.last_mut()
    {
        last.open_right = true;
    }
}
