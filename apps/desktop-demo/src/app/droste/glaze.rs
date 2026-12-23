// The glaze of a tile: white fired over clay, never the same white twice,
// with a soft rounded edge that takes the light on its upper left. The white
// has no edge of its own, so a small painting of it shows it whole, and the
// edge is the same on every tile. A tile then shades each of its pixels once
// for the glaze.

use cranpose_ui::{Brush, Color, DrawScope, ImageBitmap, ImageSampling, Point, Rect};

use super::{
    painter::{byte, narrow, speck},
    plan::Cell,
};

// What shows between the tiles.
pub(super) const GROUT: Color = Color(0.56, 0.545, 0.48, 1.0);
const JOINT_SHADOW: Color = Color(0.24, 0.23, 0.20, 0.62);

const WARM: Color = Color(0.992, 0.968, 0.912, 1.0);
const COOL: Color = Color(0.905, 0.930, 0.975, 1.0);
// Where the glaze lies thick it takes more light, where it ran thin the clay
// greys it.
const THICK: Color = Color(1.0, 1.0, 1.0, 0.55);
const THIN: Color = Color(0.62, 0.67, 0.76, 0.17);
const LIT: Color = Color(1.0, 1.0, 1.0, 1.0);
const DARK: Color = Color(0.45, 0.48, 0.54, 1.0);

// The pixels the white of one tile takes along a side.
const WHITE_PIXELS: usize = 16;
// The joint around a tile, the turn of the tile's corners and how far the
// edge reaches into it, in tiles.
const GAP: f32 = 0.010;
const TURN: f32 = 0.028;
const EDGE: f32 = 0.06;

fn over(under: Color, laid: Color, cover: f32) -> Color {
    let share = laid.3 * cover;
    let alpha = share + under.3 * (1.0 - share);
    if alpha <= 0.0 {
        return Color(0.0, 0.0, 0.0, 0.0);
    }
    let mixed = |laid: f32, below: f32| (laid * share + below * under.3 * (1.0 - share)) / alpha;
    Color(
        mixed(laid.0, under.0),
        mixed(laid.1, under.1),
        mixed(laid.2, under.2),
        alpha,
    )
}

fn shade(Color(r, g, b, _): Color, by: f32) -> Color {
    Color(r * by, g * by, b * by, 1.0)
}

fn fired(
    (width, height): (usize, usize),
    colour: impl Fn(usize, usize) -> Color,
) -> Option<ImageBitmap> {
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        for column in 0..width {
            let Color(r, g, b, a) = colour(column, row);
            pixels.extend_from_slice(&[r, g, b, a].map(|channel| byte(channel * 255.0)));
        }
    }
    ImageBitmap::from_rgba8(narrow(width), narrow(height), pixels).ok()
}

// The white of the tile or slab numbered `seed`, which is `size` tiles big.
struct White {
    tones: [Color; 2],
    // Where the first tone goes over into the second one, for each tile
    // right and down.
    along: Point,
    // Colour, middle and reach.
    spots: [(Color, Point, f32); 2],
}

impl White {
    fn new(seed: u32, (width, height): (f32, f32)) -> Self {
        let pick = |index: i32| speck(index, 3, seed);
        let tone = over(WARM, COOL, pick(1));
        let bright = 0.955 + 0.045 * pick(2);
        let (across, down) = (width.min(2.0), height);
        let squared = across * across + down * down;
        let at = |x: i32, y: i32| Point::new(width * pick(x), height * pick(y));
        Self {
            tones: [shade(tone, bright), shade(tone, bright * 0.955)],
            along: Point::new(across / squared, down / squared),
            spots: [
                (THICK, at(3, 4), 0.62 + 0.3 * pick(5)),
                (THIN, at(6, 7), 0.55 + 0.3 * pick(8)),
            ],
        }
    }

    // The colour `x` tiles right and `y` tiles down.
    fn at(&self, x: f32, y: f32) -> Color {
        let share = (x * self.along.x + y * self.along.y).clamp(0.0, 1.0);
        self.spots.iter().fold(
            over(self.tones[0], self.tones[1], share),
            |under, &(spot, middle, reach)| {
                let away = (x - middle.x).hypot(y - middle.y) / reach;
                over(under, spot, (1.0 - away).max(0.0))
            },
        )
    }
}

fn middle(pixel: usize) -> f32 {
    (pixel as f32 + 0.5) / WHITE_PIXELS as f32
}

// The whites of a wall of `columns` by `rows` tiles.
pub(super) fn whites((columns, rows): (i32, i32)) -> Option<ImageBitmap> {
    let whites: Vec<White> = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| Cell { column, row }))
        .map(|cell| White::new(cell.seed(), (1.0, 1.0)))
        .collect();
    let across = usize::try_from(columns).ok()?;
    fired(
        (across * WHITE_PIXELS, whites.len() / across * WHITE_PIXELS),
        |x, y| {
            let white = &whites[y / WHITE_PIXELS * across + x / WHITE_PIXELS];
            white.at(middle(x % WHITE_PIXELS), middle(y % WHITE_PIXELS))
        },
    )
}

// The part of the whites that shows `cell`.
pub(super) fn white_of(cell: Cell) -> Rect {
    let pixels = WHITE_PIXELS as f32;
    inner(
        cell.column as f32 * pixels,
        cell.row as f32 * pixels,
        (pixels, pixels),
    )
}

// A white to the middles of its outer pixels, so nothing of the one beside
// it shows.
pub(super) fn inner(x: f32, y: f32, (width, height): (f32, f32)) -> Rect {
    Rect {
        x: x + 0.5,
        y: y + 0.5,
        width: width - 1.0,
        height: height - 1.0,
    }
}

// The white of a slab `width` by `height` tiles big.
pub(super) fn slab_white((width, height): (f32, f32)) -> Option<ImageBitmap> {
    let pixels = |length: f32| super::painter::pixels(length * WHITE_PIXELS as f32).max(1);
    let white = White::new(1709, (width, height));
    fired((pixels(width), pixels(height)), |x, y| {
        white.at(middle(x), middle(y))
    })
}

// The joint around a tile `side` pixels wide and the edge of its glaze, with
// nothing over the rest of the tile.
pub(super) fn joint(side: usize) -> Option<ImageBitmap> {
    let tile = side as f32;
    // How much of a pixel lies within a shape whose edge lies `outside`
    // pixels from it.
    let cover = |outside: f32| (0.5 - outside).clamp(0.0, 1.0);
    let rounded = |x: f32, y: f32| {
        let reach = 0.5 - GAP - TURN;
        let (dx, dy) = ((x - 0.5).abs() - reach, (y - 0.5).abs() - reach);
        let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - TURN;
        cover(outside * tile)
    };
    // A line of the edge's light, along the side of the tile that starts at
    // the near end of `along`, over the points `across` tiles from it.
    let line = |along: f32, across: f32| {
        let ends = (along - 0.5).abs() - (0.5 - GAP - 0.040);
        let sides = (across - GAP - 0.010).abs() - 0.008;
        cover(ends * tile) * cover(sides * tile)
    };
    fired((side, side), |column, row| {
        let (x, y) = ((column as f32 + 0.5) / tile, (row as f32 + 0.5) / tile);
        let rim = x.min(y).min(1.0 - x).min(1.0 - y);
        if rim > EDGE {
            return Color(0.0, 0.0, 0.0, 0.0);
        }
        let ground = over(GROUT, JOINT_SHADOW, rounded(x - 0.007, y - 0.009));
        let mut laid = Color(ground.0, ground.1, ground.2, 1.0 - rounded(x, y));
        for (light, strength, cover) in [
            (LIT, 0.95, line(x, y)),
            (LIT, 0.80, line(y, x)),
            (DARK, 0.34, line(x, 1.0 - y)),
            (DARK, 0.28, line(y, 1.0 - x)),
        ] {
            laid = over(laid, light, strength * cover);
        }
        laid
    })
}

// Covers `scope` with the part `shown` of `white` and with the edge and the
// joint of `joint`, for tiles `tile` points wide.
pub(super) fn glaze(
    scope: &mut dyn DrawScope,
    (white, shown): (ImageBitmap, Rect),
    joint: &ImageBitmap,
    tile: f32,
) {
    let size = scope.size();
    let whole = Rect::from_size(size);
    scope.draw_image_src_sampled(white, shown, whole, 1.0, None, ImageSampling::Linear);
    // The joint in whole pixels: a corner, what lies between the corners,
    // and the other corner.
    let side = joint.width() as f32;
    let corner = (EDGE * side).ceil();
    let near = corner * tile / side;
    let cuts = |length: f32| {
        [
            (0.0, corner, 0.0, near),
            (corner, side - 2.0 * corner, near, length - 2.0 * near),
            (side - corner, corner, length - near, near),
        ]
    };
    let mut lay = |(from_x, wide, x, width), (from_y, tall, y, height)| {
        scope.draw_image_src_sampled(
            joint.clone(),
            Rect {
                x: from_x,
                y: from_y,
                width: wide,
                height: tall,
            },
            Rect {
                x,
                y,
                width,
                height,
            },
            1.0,
            None,
            ImageSampling::Linear,
        );
    };
    let (columns, [top, middle, bottom]) = (cuts(size.width), cuts(size.height));
    for row in [top, bottom] {
        if size.width < 1.5 * tile {
            lay((0.0, side, 0.0, size.width), row);
        } else {
            for column in columns {
                lay(column, row);
            }
        }
    }
    lay(columns[0], middle);
    lay(columns[2], middle);
}

// A corner broken off to the clay, on one tile of many.
pub(super) fn chip(scope: &mut dyn DrawScope, seed: u32, tile: f32) {
    if speck(9, 9, seed) > 0.07 {
        return;
    }
    let size = scope.size();
    let corner = Point::new(
        if speck(10, 9, seed) > 0.5 {
            size.width
        } else {
            0.0
        },
        if speck(11, 9, seed) > 0.5 {
            size.height
        } else {
            0.0
        },
    );
    for (reach, color) in [
        (0.074, Color(0.86, 0.80, 0.70, 1.0)),
        (0.060, Color(0.60, 0.36, 0.24, 1.0)),
        (0.040, Color(0.70, 0.45, 0.31, 1.0)),
    ] {
        scope.draw_circle(Brush::solid(color), corner, reach * tile);
    }
}
