// The wall with all on it that stays, laid out once.

use cranpose_core::with_key;
use cranpose_ui::{composable, Box, BoxSpec, Brush, Modifier};

use super::{
    brass_plate::BrassPlate,
    frame_shadow::FrameShadow,
    gallery::{Gallery, Painting},
    glaze::GROUT,
    picture_frame::PictureFrame,
    picture_lamp::PictureLamp,
    plan::{PlacedTile, WallPlan},
    slab::{Slab, SlabKind},
    tableau::Tableau,
    tile::{Picture, Tile},
};

#[composable(no_skip)]
pub(super) fn Wall(
    plan: WallPlan,
    gallery: Gallery,
    on_tap: impl Fn(PlacedTile, Picture) + Clone + 'static,
) {
    Box(
        Modifier::empty().size(plan.size).draw_behind(move |scope| {
            // The joint around the slabs that hang over the wall.
            for hung in [plan.legend, plan.slider] {
                scope.draw_rect_at(hung, Brush::solid(GROUT));
            }
        }),
        BoxSpec::default(),
        move || {
            for placed in plan.tiles() {
                let gallery = gallery.clone();
                let on_tap = on_tap.clone();
                with_key(&placed.cell, || {
                    Tile(placed, gallery, move |picture| on_tap(placed, picture));
                });
            }
            Tableau(
                plan.vase,
                Painting::Vase,
                "Vase with flowers",
                gallery.clone(),
            );
            Tableau(
                plan.ship,
                Painting::Harbour,
                "Ship off a harbour",
                gallery.clone(),
            );
            Slab(SlabKind::Hint, plan, gallery.clone(), || {});
            FrameShadow(plan);
            PictureFrame(plan, gallery.clone());
            PictureLamp(plan);
            BrassPlate(plan);
        },
    );
}
