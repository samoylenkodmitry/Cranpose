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

fn touching(areas: &[ClipBounds], area: ClipBounds) -> Option<usize> {
    areas.iter().position(|&other| touch(other, area))
}

pub(crate) fn add_area(areas: &mut Vec<ClipBounds>, mut area: ClipBounds) {
    // No two areas the list holds touch, so an area inside the last one
    // touches no other: the loop would take the last one out and put it
    // back as it was.
    if areas.last().is_some_and(|last| last.holds(area)) {
        return;
    }
    while let Some(index) = touching(areas, area) {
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

// Joins `areas` while they are too many to draw one by one, each time the
// two whose join takes in the fewest pixels that neither covers, so that
// changes far apart do not draw the still pixels between them again.
#[inline]
pub(crate) fn merge_areas(areas: &mut Vec<ClipBounds>) {
    if areas.len() > MAX_AREAS {
        join_cheapest(areas);
    }
}

// The one of the areas after another whose join with it takes in the fewest
// still pixels, and the first of several such ones.
#[derive(Clone, Copy)]
enum Partner {
    At(u8),
    // It is another area now, or gone.
    Lost,
    // The area that seeks one is another one itself.
    Moved,
}

// What the joins of a list know from one to the next. A join moves a few areas
// in the list and the partners of the others last, so the work grows with the
// square of the number of areas.
struct Pairs {
    partners: [Partner; FULL],
    // The still pixels in the join of each area with its partner.
    still: [i64; FULL],
}

impl Pairs {
    // Takes the area at `second` for a partner of the one at `first` where it
    // is a better one.
    fn offer(&mut self, areas: &[ClipBounds], first: usize, second: usize) {
        let still = still_pixels(areas[first], areas[second]);
        let better = match self.partners[first] {
            Partner::At(slot) => (still, second) < (self.still[first], usize::from(slot)),
            Partner::Lost | Partner::Moved => true,
        };
        if better {
            self.partners[first] = Partner::At(second as u8);
            self.still[first] = still;
        }
    }

    // Brings the partners up to date and gives the first of the cheapest pairs.
    fn cheapest(&mut self, areas: &[ClipBounds]) -> (usize, usize) {
        let count = areas.len().min(FULL);
        for first in 0..count {
            if let Partner::At(slot) = self.partners[first] {
                let slot = usize::from(slot);
                if slot >= count || matches!(self.partners[slot], Partner::Moved) {
                    self.partners[first] = Partner::Lost;
                }
            }
        }
        for moved in 1..count {
            if matches!(self.partners[moved], Partner::Moved) {
                for first in 0..moved {
                    if matches!(self.partners[first], Partner::At(_)) {
                        self.offer(areas, first, moved);
                    }
                }
            }
        }
        let mut cheapest = (0, 1);
        for first in 0..count - 1 {
            if !matches!(self.partners[first], Partner::At(_)) {
                for second in first + 1..count {
                    self.offer(areas, first, second);
                }
            }
            if let Partner::At(slot) = self.partners[first]
                && (first == 0 || self.still[first] < self.still[cheapest.0])
            {
                cheapest = (first, usize::from(slot));
            }
        }
        cheapest
    }

    fn moved(&mut self, slot: usize) {
        if let Some(partner) = self.partners.get_mut(slot) {
            *partner = Partner::Moved;
        }
    }

    fn take(&mut self, areas: &mut Vec<ClipBounds>, slot: usize) -> ClipBounds {
        self.moved(slot);
        areas.swap_remove(slot)
    }
}

#[inline(never)]
fn join_cheapest(areas: &mut Vec<ClipBounds>) {
    let mut pairs = Pairs {
        partners: [Partner::Moved; FULL],
        still: [0; FULL],
    };
    while areas.len() > MAX_AREAS {
        let (first, second) = pairs.cheapest(areas);
        let second = pairs.take(areas, second);
        let mut joined = union(second, pairs.take(areas, first));
        while let Some(slot) = touching(areas, joined) {
            joined = union(pairs.take(areas, slot), joined);
        }
        pairs.moved(areas.len());
        areas.push(joined);
    }
}
