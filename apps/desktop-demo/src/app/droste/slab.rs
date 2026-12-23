// A long tile with a painted border around what lies on it.

use cranpose_ui::{composable, Alignment, Box, BoxSpec, Modifier, Rect, Size};

use super::{
    gallery::{Gallery, Painting},
    glaze::{glaze, inner},
    motifs::TILE_UNITS,
    plan::WallPlan,
    tile::paint,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SlabKind {
    Legend,
    WindSlider,
    Hint,
}

// How many lines of lettering a slab holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lines {
    One,
    Two,
}

impl Lines {
    // How tall a slab for them is, in the units it is painted in.
    pub(super) fn units(self) -> f32 {
        match self {
            Self::One => TILE_UNITS,
            Self::Two => 2.0 * TILE_UNITS,
        }
    }
}

impl SlabKind {
    pub(super) const ALL: [Self; 3] = [Self::Legend, Self::WindSlider, Self::Hint];

    pub(super) fn place(self, plan: &WallPlan) -> Rect {
        match self {
            Self::Legend => plan.legend,
            Self::WindSlider => plan.slider,
            Self::Hint => plan.hint,
        }
    }

    pub(super) fn lines(self, plan: &WallPlan) -> Lines {
        if self.place(plan).height > 1.5 * plan.tile {
            Lines::Two
        } else {
            Lines::One
        }
    }
}

#[composable(no_skip)]
pub(super) fn Slab(
    kind: SlabKind,
    plan: WallPlan,
    gallery: Gallery,
    content: impl FnMut() + 'static,
) {
    let rect = kind.place(&plan);
    Box(
        Modifier::empty()
            .absolute_offset(rect.x, rect.y)
            .size(Size::new(rect.width, rect.height))
            .draw_behind(move |scope| {
                if let (Some(white), Some(joint)) = (
                    gallery.painting(Painting::White(kind)),
                    gallery.painting(Painting::Joint),
                ) {
                    let shown = inner(0.0, 0.0, (white.width() as f32, white.height() as f32));
                    glaze(scope, (white, shown), &joint, plan.tile);
                }
                let whole = Rect::from_size(scope.size());
                paint(scope, &gallery, Painting::Border(kind), whole, 0.92);
            }),
        BoxSpec::new().content_alignment(Alignment::CENTER),
        content,
    );
}
