// The tiles a person tapped. Such a tile hangs over the wall on a layer of
// its own, so the tap draws one tile and the ripple starts at once. When
// nothing moves any more, it is fired into the wall.

use std::rc::Rc;

use cranpose_core::{mutableStateListOf, remember, with_key, LaunchedEffect, SnapshotStateList};
use cranpose_ui::composable;

use super::{
    brass_plate::BrassPlate,
    copies::Copies,
    gallery::Gallery,
    hanging::Hanging,
    picture_frame::PictureFrame,
    picture_lamp::PictureLamp,
    plan::{PlacedTile, WallPlan},
    tile::{LooseTile, Picture},
    view::View,
};

#[derive(Clone)]
pub(super) struct Loose(SnapshotStateList<(PlacedTile, Picture)>);

#[expect(non_snake_case, reason = "named after Compose's remember functions")]
#[track_caller]
pub(super) fn rememberLoose() -> Loose {
    remember(|| Loose(mutableStateListOf([]))).with(Clone::clone)
}

impl Loose {
    // Hangs the tile at `placed` over the wall, with what `picture` shows.
    pub(super) fn hang(&self, placed: PlacedTile, picture: Picture) {
        let hangs = self
            .0
            .to_vec()
            .iter()
            .any(|(hung, _)| hung.cell == placed.cell);
        if !hangs {
            self.0.push((placed, picture));
        }
    }

    fn fire(&self) {
        for (_, picture) in self.0.to_vec() {
            picture.fire();
        }
        self.0.clear();
    }
}

#[composable(no_skip)]
pub(super) fn LooseTiles(
    plan: WallPlan,
    copies: Rc<Copies>,
    gallery: Gallery,
    view: View,
    loose: Loose,
) {
    for (placed, picture) in loose.0.to_vec() {
        let (copies, gallery) = (Rc::clone(&copies), gallery.clone());
        with_key(&placed.cell, || {
            Hanging(plan, copies, view, placed.rect, move || {
                LooseTile(placed, gallery.clone(), picture);
                // What throws its shadow on the tiles beside it.
                PictureFrame(plan, gallery.clone());
                PictureLamp(plan);
                BrassPlate(plan);
            });
        });
    }
}

// Fires the loose tiles into the wall when all is `still`.
#[composable(no_skip)]
pub(super) fn FireLoose(loose: Loose, still: bool) {
    LaunchedEffect(still, async move |_| {
        if still {
            loose.fire();
        }
    });
}
