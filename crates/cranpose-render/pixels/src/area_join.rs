// The list of the areas that changed since the last frame: no two of them
// touch, and few enough stay to draw one by one.

use crate::draw::ClipBounds;

const MAX_AREAS: usize = 8;

// The most areas that the list holds. Each further one joins another at once,
// so a frame of many small changes costs no more than their number times this.
const FULL: usize = 96;

fn union(a: ClipBounds, b: ClipBounds) -> ClipBounds {
    ClipBounds {
        min_x: a.min_x.min(b.min_x),
        min_y: a.min_y.min(b.min_y),
        max_x: a.max_x.max(b.max_x),
        max_y: a.max_y.max(b.max_y),
    }
}

fn touch(a: ClipBounds, b: ClipBounds) -> bool {
    a.min_x <= b.max_x && b.min_x <= a.max_x && a.min_y <= b.max_y && b.min_y <= a.max_y
}

pub(crate) fn add_area(areas: &mut Vec<ClipBounds>, mut area: ClipBounds) {
    // No two areas the list holds touch, so an area inside the last one
    // touches no other: the loop would take the last one out and put it
    // back as it was.
    if areas.last().is_some_and(|last| last.holds(area)) {
        return;
    }
    while let Some(index) = areas.iter().position(|other| touch(*other, area)) {
        area = union(areas.swap_remove(index), area);
    }
    areas.push(area);
    if areas.len() > FULL {
        join_last(areas);
    }
}

// Joins the last area with the one whose join takes in the fewest still
// pixels.
#[cold]
#[inline(never)]
fn join_last(areas: &mut Vec<ClipBounds>) {
    let Some(last) = areas.pop() else {
        return;
    };
    let partner = (0..areas.len()).min_by_key(|&index| still_pixels(areas[index], last));
    if let Some(partner) = partner {
        let joined = union(areas.swap_remove(partner), last);
        add_area(areas, joined);
    }
}

fn pixels(area: ClipBounds) -> i64 {
    i64::from(area.max_x - area.min_x) * i64::from(area.max_y - area.min_y)
}

// The pixels of the join of `a` and `b` that neither covers.
fn still_pixels(a: ClipBounds, b: ClipBounds) -> i64 {
    pixels(union(a, b)) - pixels(a) - pixels(b)
}

// An area, and the first of the ones after it in the list whose join with it
// takes in the fewest still pixels.
#[derive(Clone, Copy)]
struct Pair {
    area: ClipBounds,
    partner: usize,
    still: i64,
}

impl Pair {
    const NONE: Self = Self {
        area: ClipBounds {
            min_x: 0,
            min_y: 0,
            max_x: 0,
            max_y: 0,
        },
        partner: usize::MAX,
        still: i64::MAX,
    };

    fn of(areas: &[ClipBounds], first: usize) -> Self {
        let mut pair = Self {
            area: areas[first],
            ..Self::NONE
        };
        for (second, &other) in areas.iter().enumerate().skip(first + 1) {
            pair.offer(second, other);
        }
        pair
    }

    // Takes the area `other` at `partner` where their join takes in fewer still
    // pixels, or as few and it comes earlier in the list.
    fn offer(&mut self, partner: usize, other: ClipBounds) {
        let still = still_pixels(self.area, other);
        if (still, partner) < (self.still, self.partner) {
            (self.still, self.partner) = (still, partner);
        }
    }
}

// Joins `areas` while they are too many to draw one by one, each time the
// two whose join takes in the fewest pixels that neither covers, so that
// changes far apart do not draw the still pixels between them again.
#[inline]
pub(crate) fn merge_areas(areas: &mut Vec<ClipBounds>) {
    if areas.len() > MAX_AREAS {
        join_cheapest(areas);
    }
}

// A join moves a few areas in the list. The pair of every other area lasts,
// unless its partner moved, so the work grows with the square of their number.
#[inline(never)]
fn join_cheapest(areas: &mut Vec<ClipBounds>) {
    // Two lists put together may hold more.
    while areas.len() > FULL {
        join_last(areas);
    }
    let mut pairs = [Pair::NONE; FULL];
    while areas.len() > MAX_AREAS {
        let pairs = &mut pairs[..areas.len()];
        for first in 0..pairs.len() {
            let Pair { area, partner, .. } = pairs[first];
            let lasts = area == areas[first]
                && (pairs.get(partner)).is_some_and(|pair| pair.area == areas[partner]);
            if !lasts {
                pairs[first].partner = usize::MAX;
            }
        }
        for moved in 1..pairs.len() {
            let area = areas[moved];
            if pairs[moved].area != area {
                for pair in pairs[..moved]
                    .iter_mut()
                    .filter(|pair| pair.partner != usize::MAX)
                {
                    pair.offer(moved, area);
                }
            }
        }
        for (first, pair) in pairs.iter_mut().enumerate() {
            if pair.partner == usize::MAX {
                *pair = Pair::of(areas, first);
            }
        }
        let cheapest = (0..pairs.len()).min_by_key(|&first| pairs[first].still);
        let Some(first) = cheapest else {
            return;
        };
        let second = areas.swap_remove(pairs[first].partner);
        let joined = union(second, areas.swap_remove(first));
        add_area(areas, joined);
    }
}
