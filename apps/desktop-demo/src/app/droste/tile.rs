// A tile of the wall. A tap on a painted one paints the next picture on it.

use cranpose_core::{mutableStateOf, remember, MutableState};
use cranpose_ui::{
    composable, Box, BoxSpec, DrawScope, ImageSampling, Indication, Modifier, Point, Rect, Size,
};

use super::{
    gallery::{Gallery, Painting},
    glaze::{chip, glaze, white_of},
    motifs::{Motif, CORNER_UNITS, TILE_UNITS},
    painter::speck,
    plan::{Cell, Corners, Ground, PlacedTile},
};

impl Cell {
    // A number of its own for the chances of a tile.
    pub(super) fn seed(self) -> u32 {
        self.column.cast_unsigned().wrapping_mul(97) ^ self.row.cast_unsigned().wrapping_mul(8191)
    }

    // The picture the wall was laid with here: no two neighbours show the
    // same.
    fn first_motif(self) -> usize {
        let count = Motif::ALL.len();
        let along = self.column.rem_euclid(1024) * 4 + self.row.rem_euclid(1024) * 7 + 10;
        usize::try_from(along).unwrap_or(0) % count
    }
}

// Which picture a painted tile shows.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Picture {
    // The one that a person picked last.
    picked: MutableState<usize>,
    // The one that the wall was fired with.
    fired: MutableState<usize>,
}

impl Picture {
    fn of(cell: Cell) -> Self {
        Self {
            picked: mutableStateOf(cell.first_motif()),
            fired: mutableStateOf(cell.first_motif()),
        }
    }

    fn pick_next(self) {
        self.picked
            .set((self.picked.get_non_reactive() + 1) % Motif::ALL.len());
    }

    // Paints the picked one on the wall.
    pub(super) fn fire(self) {
        self.fired.set(self.picked.get_non_reactive());
    }
}

// What a screen reader tells of the tile at `cell`. Pictures repeat on the
// wall, so the place tells two of them apart.
fn description(motif: Motif, cell: Cell) -> String {
    let (row, column) = (cell.row + 1, cell.column + 1);
    format!("{}, row {row}, column {column}", motif.name())
}

fn place(rect: Rect) -> Modifier {
    Modifier::empty()
        .absolute_offset(rect.x, rect.y)
        .size(Size::new(rect.width, rect.height))
}

#[composable(no_skip)]
pub(super) fn Tile(placed: PlacedTile, gallery: Gallery, on_tap: impl Fn(Picture) + 'static) {
    let PlacedTile { cell, rect, ground } = placed;
    match ground {
        Ground::Bare | Ground::Shared => {
            Box(
                place(rect).draw_behind(move |scope| {
                    bare_face(scope, cell, &gallery);
                    // A chip would sit in the middle of a shared picture.
                    if ground == Ground::Bare {
                        let side = scope.size().width;
                        chip(scope, cell.seed(), side);
                    }
                }),
                BoxSpec::default(),
                || {},
            );
        }
        Ground::Painted(corners) => {
            let picture = remember(move || Picture::of(cell)).with(|picture| *picture);
            let motif = Motif::ALL[picture.picked.get()];
            Box(
                place(rect)
                    .draw_behind(move |scope| {
                        painted_face(scope, (cell, corners), &gallery, picture.fired);
                    })
                    .content_description(description(motif, cell))
                    .clickable_with_indication(Indication::NONE, move |_| {
                        picture.pick_next();
                        on_tap(picture);
                    }),
                BoxSpec::default(),
                || {},
            );
        }
    }
}

// A tapped tile with the picture that a person picked, off the wall.
#[composable(no_skip)]
pub(super) fn LooseTile(placed: PlacedTile, gallery: Gallery, picture: Picture) {
    let Ground::Painted(corners) = placed.ground else {
        return;
    };
    Box(
        place(placed.rect).draw_behind(move |scope| {
            painted_face(scope, (placed.cell, corners), &gallery, picture.picked);
        }),
        BoxSpec::default(),
        || {},
    );
}

fn painted_face(
    scope: &mut dyn DrawScope,
    (cell, corners): (Cell, Corners),
    gallery: &Gallery,
    shown: MutableState<usize>,
) {
    bare_face(scope, cell, gallery);
    corner_flowers(scope, corners, gallery);
    let whole = Rect::from_size(scope.size());
    let ink = 0.80 + 0.20 * speck(4, 4, cell.seed());
    let motif = Motif::ALL[shown.get()];
    paint(scope, gallery, Painting::Tile(motif), whole, ink);
}

// Lays `painting` over `rect` as strong as `ink`, from 0 to 1.
pub(super) fn paint(
    scope: &mut dyn DrawScope,
    gallery: &Gallery,
    painting: Painting,
    rect: Rect,
    ink: f32,
) {
    if let Some(image) = gallery.painting(painting) {
        scope.draw_image_at_sampled(rect, image, ink, None, ImageSampling::Linear);
    }
}

fn bare_face(scope: &mut dyn DrawScope, cell: Cell, gallery: &Gallery) {
    let side = scope.size().width;
    if let (Some(whites), Some(joint)) = (
        gallery.painting(Painting::Whites),
        gallery.painting(Painting::Joint),
    ) {
        glaze(scope, (whites, white_of(cell)), &joint, side);
    }
}

// The quarters of the ornaments where tiles meet.
fn corner_flowers(scope: &mut dyn DrawScope, corners: Corners, gallery: &Gallery) {
    let side = scope.size().width;
    let Some(flower) = corners
        .contains(&true)
        .then(|| gallery.painting(Painting::CornerFlower))
        .flatten()
    else {
        return;
    };
    let reach = side * 0.5 * CORNER_UNITS / TILE_UNITS;
    let inset = 0.012 * side;
    let half = flower.width() as f32 * 0.5;
    let cut = half * inset / reach;
    for (index, right, down) in [(0, 0.0, 0.0), (1, 1.0, 0.0), (2, 0.0, 1.0), (3, 1.0, 1.0)] {
        if !corners[index] {
            continue;
        }
        let from = Point::new(
            if right > 0.0 { side - reach } else { inset },
            if down > 0.0 { side - reach } else { inset },
        );
        scope.draw_image_src_sampled(
            flower.clone(),
            Rect {
                x: if right > 0.0 { 0.0 } else { half + cut },
                y: if down > 0.0 { 0.0 } else { half + cut },
                width: half - cut,
                height: half - cut,
            },
            Rect {
                x: from.x,
                y: from.y,
                width: reach - inset,
                height: reach - inset,
            },
            0.92,
            None,
            ImageSampling::Linear,
        );
    }
}
