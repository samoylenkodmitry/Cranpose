// The number on each copy's plate. The copies share one painting, so their
// digits do not lie on it: one strip of digits is laid out once, and each
// digit of each plate is a small mesh over the plate that shows its part of
// the strip.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::collections::map::HashMap;
use cranpose_ui::{
    composable,
    space::{MeshSurface, MeshSurfaces, TextureEdges},
    Box, BoxSpec, Modifier, Rect, Row, RowSpec, Size, Text,
};

use super::{
    copies::{Copies, Patch},
    lettering::{lettering, CUT},
    plan::WallPlan,
    view::View,
};

const GLYPHS: [&str; 11] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "\u{2212}"];
const MINUS: usize = 10;
// The most digits a plate shows.
const PLACES: usize = 4;

// From a digit to the next one on a plate, in units.
const ADVANCE: f32 = 1.55;

// The size of a digit's part of the strip, for a plate `u` points to a unit.
// The italics lean out of their advance, so a part is wider than that: it
// would show the edge of its neighbours otherwise.
fn cell(u: f32) -> Size {
    Size::new((1.0 + ADVANCE) * u, 2.6 * u)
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
    // The digits by place and glyph.
    digits: RefCell<HashMap<(usize, usize), Patch>>,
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
            for (place, glyph) in glyphs(level.saturating_add(inward).saturating_add(2)).enumerate()
            {
                let digit = digits
                    .entry((place, glyph))
                    .or_insert_with(|| self.digit(place, glyph));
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

    fn digit(&self, place: usize, glyph: usize) -> Patch {
        let (plate, size) = (self.plan.plate, cell(self.plan.u));
        let count = GLYPHS.len() as f32;
        self.copies.patch(
            Rect {
                x: plate.x + (6.7 - 0.5 + place as f32 * ADVANCE) * self.plan.u,
                y: plate.y + 0.5 * (plate.height - size.height),
                width: size.width,
                height: size.height,
            },
            (
                Rect {
                    x: glyph as f32 / count,
                    y: 0.0,
                    width: 1.0 / count,
                    height: 1.0,
                },
                TextureEdges::Seams,
            ),
        )
    }
}

// The strip of digits, shown a digit at a time on the plates.
#[composable(no_skip)]
pub(super) fn Numerals(plan: WallPlan, numbering: Rc<Numbering>, view: View) {
    let size = cell(plan.u);
    let count = GLYPHS.len() as f32;
    Row(
        Modifier::empty()
            .size(Size::new(size.width * count, size.height))
            .mesh_surfaces(move || numbering.surfaces(view.level(), view.wind.get())),
        RowSpec::default(),
        move || {
            for glyph in GLYPHS {
                Box(
                    Modifier::empty().size(size),
                    BoxSpec::new().content_alignment(cranpose_ui::Alignment::CENTER),
                    move || {
                        Text(glyph, Modifier::empty(), lettering(2.05 * plan.u, CUT));
                    },
                );
            }
        },
    );
}
