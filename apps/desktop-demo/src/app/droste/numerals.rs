// The number on each copy's plate. The copies share one painting, so their
// digits do not lie on it: one strip of digits is laid out once, and each
// digit of each plate is a small mesh over the plate that shows its part of
// the strip. The strip holds the digits in several sizes, a row each, so a
// small copy reads its number from a row about as small as it shows.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::collections::map::HashMap;
use cranpose_ui::{
    composable,
    space::{MeshSurface, MeshSurfaces, TextureEdges},
    Alignment, Box, BoxSpec, Modifier, Rect, Size, Text,
};

use super::{
    copies::{Copies, Patch, NUMBERED},
    lettering::{lettering, CUT},
    plan::{WallPlan, STEP},
    view::View,
};

const GLYPHS: [&str; 11] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "\u{2212}"];
const MINUS: usize = 10;
// The most digits a plate shows.
const PLACES: usize = 4;
// One size for the copy in the middle of the view and those around it, and
// one for each step further in that still has a number.
const SIZES: i32 = NUMBERED + 1;

// From a digit to the next one on a plate, in units.
const ADVANCE: f32 = 1.55;

// The size of a digit's part of the strip, for a plate `u` points to a unit.
// The italics lean out of their advance, so a part is wider than that: it
// would show the edge of its neighbours otherwise.
fn cell(u: f32) -> Size {
    Size::new((1.0 + ADVANCE) * u, 2.6 * u)
}

// How much smaller the row `size` is than the first one.
fn shrunk(size: i32) -> f32 {
    STEP.powi(-size)
}

// How high the first `sizes` rows are, for a first row one high.
fn rows(sizes: i32) -> f32 {
    (0..sizes).map(shrunk).sum()
}

fn strip(u: f32) -> Size {
    let largest = cell(u);
    Size::new(
        largest.width * GLYPHS.len() as f32,
        largest.height * rows(SIZES),
    )
}

// Where `glyph` stands on that strip in the row `size`.
fn on_strip(u: f32, size: i32, glyph: usize) -> Rect {
    let largest = cell(u);
    let width = largest.width * shrunk(size);
    Rect {
        x: glyph as f32 * width,
        y: largest.height * rows(size),
        width,
        height: largest.height * shrunk(size),
    }
}

// Which glyphs `number` takes, from the left.
fn glyphs(number: i32) -> impl Iterator<Item = usize> {
    let mut left = number.unsigned_abs();
    let mut digits = [None; PLACES];
    for digit in digits.iter_mut().rev() {
        *digit = usize::try_from(left % 10).ok();
        left /= 10;
        if left == 0 {
            break;
        }
    }
    (number < 0)
        .then_some(MINUS)
        .into_iter()
        .chain(digits.into_iter().flatten())
}

pub(super) struct Numbering {
    plan: WallPlan,
    copies: Rc<Copies>,
    // The digits by size, place and glyph.
    digits: RefCell<HashMap<(i32, usize, usize), Patch>>,
}

impl Numbering {
    pub(super) fn new(plan: WallPlan, copies: Rc<Copies>) -> Self {
        Self {
            plan,
            copies,
            digits: RefCell::default(),
        }
    }

    // The digits on the plates of the copies in view from `level` on.
    fn surfaces(&self, level: i32, wind: f32) -> MeshSurfaces {
        let mut digits = self.digits.borrow_mut();
        let mut surfaces = Vec::with_capacity(8);
        for inward in self.copies.numbered(wind) {
            let (transform, material) = self.copies.digit_place((level, inward), wind);
            let size = inward.max(0);
            for (place, glyph) in glyphs(level.saturating_add(inward).saturating_add(2)).enumerate()
            {
                let digit = digits
                    .entry((size, place, glyph))
                    .or_insert_with(|| self.digit(size, place, glyph));
                surfaces.push(MeshSurface {
                    mesh: self.copies.wound_patch(digit, wind),
                    transform,
                    material: material.clone(),
                    casts_shadow: false,
                    solid: false,
                });
            }
        }
        let owner = surfaces.remove(0);
        MeshSurfaces::new(owner, surfaces)
    }

    fn digit(&self, size: i32, place: usize, glyph: usize) -> Patch {
        let (plate, u) = (self.plan.plate, self.plan.u);
        let (cell, strip) = (cell(u), strip(u));
        let shown = on_strip(u, size, glyph);
        self.copies.patch(
            Rect {
                x: plate.x + (6.7 - 0.5 + place as f32 * ADVANCE) * u,
                y: plate.y + 0.5 * (plate.height - cell.height),
                width: cell.width,
                height: cell.height,
            },
            (
                Rect {
                    x: shown.x / strip.width,
                    y: shown.y / strip.height,
                    width: shown.width / strip.width,
                    height: shown.height / strip.height,
                },
                TextureEdges::Seams,
            ),
        )
    }
}

// The strip of digits, shown a digit at a time on the plates.
#[composable(no_skip)]
pub(super) fn Numerals(plan: WallPlan, numbering: Rc<Numbering>, view: View) {
    Box(
        Modifier::empty()
            .size(strip(plan.u))
            .mesh_surfaces(move || numbering.surfaces(view.level(), view.wind.get())),
        BoxSpec::default(),
        move || {
            for size in 0..SIZES {
                for (index, glyph) in GLYPHS.into_iter().enumerate() {
                    let place = on_strip(plan.u, size, index);
                    Box(
                        Modifier::empty()
                            .absolute_offset(place.x, place.y)
                            .size(Size::new(place.width, place.height)),
                        BoxSpec::new().content_alignment(Alignment::CENTER),
                        move || {
                            Text(
                                glyph,
                                Modifier::empty(),
                                lettering(2.05 * plan.u * shrunk(size), CUT),
                            );
                        },
                    );
                }
            }
        },
    );
}
