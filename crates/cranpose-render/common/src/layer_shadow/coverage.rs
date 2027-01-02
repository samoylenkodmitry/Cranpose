use cranpose_ui_graphics::{Rect, whole};

use super::{
    CornerFan, FlatRun, ShadowRRect, ShadowRamp, ShadowTurn, overhang, pixel_centre, places_held,
    rounded_rect_contains,
};

/// How much of a shadow's color each point takes, with what all points share
/// worked out once.
#[derive(Clone, Debug, PartialEq)]
pub struct ShadowCoverage {
    shadow: ShadowRRect,
    ramp: ShadowRamp,
    fans: [CornerFan; 4],
    // The hole's rect and the radius of its corners.
    hole: Option<(Rect, f32)>,
    // Whether both halves of the umbra's middle take one coverage in every
    // row. An umbra shallower than its corners bends them apart.
    level: bool,
    // The sum of two columns that mirror each other in the middle of the
    // shadow, where such columns take one coverage.
    mirror: Option<i32>,
}

impl ShadowCoverage {
    /// The coverage of `shadow`, ramped as `ramp` says.
    pub fn new(shadow: ShadowRRect, ramp: ShadowRamp) -> Self {
        let [upper_left, upper_right, lower_right, lower_left] = shadow.radii;
        let alike = |left: f32, right: f32| left.to_bits() == right.to_bits();
        let sides = 2.0 * shadow.bounds.x + shadow.bounds.width;
        let fan = CornerFan::new(shadow.umbra_inset, upper_left);
        let mirrors = shadow.turn == ShadowTurn::NONE
            && alike(upper_left, upper_right)
            && alike(lower_left, lower_right)
            && whole::floor(sides).to_bits() == sides.to_bits();
        Self {
            shadow,
            ramp,
            fans: shadow.radii.map(|radius| {
                if alike(radius, upper_left) {
                    fan
                } else {
                    CornerFan::new(shadow.umbra_inset, radius)
                }
            }),
            hole: shadow.hole_rect().zip(shadow.hole.map(|hole| hole.radius)),
            level: shadow
                .radii
                .iter()
                .all(|&radius| radius <= shadow.umbra_inset),
            mirror: mirrors.then(|| whole::to_i32(sides) - 1),
        }
    }

    /// The coverage of the point `x`, `y`: the falloff at the offset Skia's
    /// mesh interpolates there, zero outside the shadow and in its hole.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (x, y) = self.shadow.before_turn(x, y);
        let bounds = self.shadow.bounds;
        let right_edge = bounds.x + bounds.width;
        let bottom_edge = bounds.y + bounds.height;
        if x < bounds.x || y < bounds.y || x >= right_edge || y >= bottom_edge {
            return 0.0;
        }
        if let Some((rect, radius)) = self.hole
            && rounded_rect_contains(rect, radius, x, y)
        {
            return 0.0;
        }
        self.ramped(self.shadow.along(x), self.shadow.across(y))
    }

    // The coverage `along` and `across` out from the umbra, in the corner on
    // the sides they say.
    fn ramped(&self, (along, from_left): (f32, bool), (across, from_top): (f32, bool)) -> f32 {
        let corner = match (from_left, from_top) {
            (true, true) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, false) => 3,
        };
        let offset = self.fans[corner].offset(along, across);
        self.ramp
            .falloff(self.shadow.distance_correction * (1.0 - offset))
    }

    /// The most pixels that a row within the shadow's bounds has beside its
    /// flat run, or `None` where a row can go without such a run.
    pub fn most_beside(&self) -> Option<usize> {
        if self.shadow.turn != ShadowTurn::NONE || !self.level {
            return None;
        }
        let hole = self
            .shadow
            .hole
            .map_or(0.0, |hole| hole.inset + hole.radius);
        let side = whole::ceil(hole.max(self.shadow.umbra_inset)) + 2.0;
        usize::try_from(whole::to_i32(2.0 * side)).ok()
    }

    /// How much of the shadow's color the `len` pixels from the column `first`
    /// on take in the row whose centres lie at `y`. The run it returns holds
    /// the pixels of the hole or of the umbra's middle, which take one
    /// coverage. `out` takes the coverage of the pixels beside that run, those
    /// after it right behind those before it.
    pub fn row(&self, first: i32, len: usize, y: f32, out: &mut [f32]) -> FlatRun {
        let shadow = &self.shadow;
        if shadow.turn != ShadowTurn::NONE {
            for (place, slot) in out[..len].iter_mut().enumerate() {
                *slot = self.at(pixel_centre(first, place), y);
            }
            return FlatRun::EMPTY;
        }
        let bounds = shadow.bounds;
        let right_edge = bounds.x + bounds.width;
        if y < bounds.y || y >= bounds.y + bounds.height {
            return FlatRun {
                places: 0..len,
                coverage: 0.0,
            };
        }
        let across = shadow.across(y);
        let umbra = self.ramped((0.0, true), across);
        let covered = |place: usize| {
            let x = pixel_centre(first, place);
            if x < bounds.x || x >= right_edge {
                return 0.0;
            }
            let along = shadow.along(x);
            if self.level && along.0 <= 0.0 {
                umbra
            } else {
                self.ramped(along, across)
            }
        };
        let flat = self.flat_run(first, len, y, umbra);
        let [left, right] = flat.beside(len);
        let (before, after) = out.split_at_mut(left.len());
        for (slot, place) in before.iter_mut().zip(left) {
            *slot = covered(place);
        }
        for (slot, place) in after[..right.len()].iter_mut().zip(right) {
            // The left edge holds a centre that lies on it, the right one
            // does not.
            let twin = self
                .mirror
                .filter(|_| pixel_centre(first, place) < right_edge)
                .and_then(|sum| usize::try_from(sum - 2 * first - place as i32).ok())
                .and_then(|twin| before.get(twin));
            *slot = twin.copied().unwrap_or_else(|| covered(place));
        }
        flat
    }

    // The pixels of an upright shadow's row at `y` that its hole holds, or,
    // where it holds none, those of the umbra's middle, which take `umbra`.
    fn flat_run(&self, first: i32, len: usize, y: f32, umbra: f32) -> FlatRun {
        let bounds = self.shadow.bounds;
        let half = 0.5 * bounds.width;
        let middle = bounds.x + half;
        if let Some((rect, radius)) = self.hole {
            let past = overhang(rect.y, rect.height, radius, y).max(0.0);
            let bend = if radius > 0.0 {
                (radius * radius - past * past).max(0.0).sqrt()
            } else {
                0.0
            };
            let reach = 0.5 * rect.width - radius + bend;
            let places = places_held(first, len, middle, reach, |x| {
                rounded_rect_contains(rect, radius, x, y)
            });
            if !places.is_empty() {
                return FlatRun {
                    places,
                    coverage: 0.0,
                };
            }
        }
        if !self.level {
            return FlatRun::EMPTY;
        }
        let reach = half - self.shadow.umbra_inset;
        FlatRun {
            places: places_held(first, len, middle, reach, |x| self.shadow.along(x).0 <= 0.0),
            coverage: umbra,
        }
    }

    /// What a row of pixels whose centres lie at `y` gives [`Self::row`]
    /// besides its columns: two rows with equal keys take equal coverage at
    /// every x, so a raster computes a row once for the rows alike that
    /// follow it.
    pub fn key(&self, y: f32) -> ShadowRowKey {
        let bounds = self.shadow.bounds;
        let bottom_edge = bounds.y + bounds.height;
        let (across, upper) = self.shadow.across(y);
        let hole = match self.hole {
            Some((rect, radius)) => {
                let dy = overhang(rect.y, rect.height, radius, y);
                // Along the hole's upright sides, which x the hole holds
                // does not depend on how far in the row lies.
                if dy < 0.0 {
                    HoleRow::Straight
                } else {
                    HoleRow::Curved(dy.to_bits())
                }
            }
            None => HoleRow::None,
        };
        ShadowRowKey {
            inside: !(y < bounds.y || y >= bottom_edge),
            across: across.to_bits(),
            upper,
            hole,
            turned: (self.shadow.turn != ShadowTurn::NONE).then(|| y.to_bits()),
        }
    }
}

/// What a row of a shadow passes to its coverage besides x.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowRowKey {
    inside: bool,
    // The row's distance out from the umbra toward the nearer horizontal
    // edge, by its bits, and whether that edge is the top one.
    across: u32,
    upper: bool,
    hole: HoleRow,
    // The row itself in a turned shadow, whose rows all differ, by its bits.
    turned: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoleRow {
    None,
    Straight,
    // How far the row lies past the hole's straight sides, by its bits.
    Curved(u32),
}
