// The rows of a fill in every pixel format the renderer draws: a clip that
// cuts a fill's rows leaves the pixels the fill paints inside it, a fill no
// pixel wide paints nothing, one a pixel wide paints its one column, a fill
// that reaches the last pixel of the buffer paints it, a rounded fill's rows
// are the same in a picture drawn whole and drawn by columns, the pixels that a
// corner's arc cuts take a share of the fill, a gradient paints no pixel that a
// solid leaves, and two fills that meet paint each pixel along their edge once.

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_macros::composable;
use cranpose_render_pixels::{Picture, PixelRect, PixelsRenderer, Rgb565Order};
use cranpose_ui::{Box, BoxSpec, Modifier, Size};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Point, Rect};

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;

// The bytes of the two opaque colors whose pixels the tests check.
const BACKGROUND_BYTES: [u8; 3] = [20, 30, 40];
const SOLID_BYTES: [u8; 3] = [200, 120, 40];
const BACKGROUND: Color = color(BACKGROUND_BYTES);
const SOLID: Color = color(SOLID_BYTES);
const TOP: Color = Color::from_rgb_u8(76, 201, 240);
const BOTTOM: Color = Color::from_rgb_u8(67, 97, 238);

// The box that clips the fills of `Clipped`, in pixels.
const CLIP: PixelRect = PixelRect {
    x: 16,
    y: 8,
    width: 32,
    height: 32,
};

fn gradient() -> Brush {
    Brush::vertical_gradient(vec![TOP, BOTTOM], 0.0, f32::INFINITY)
}

fn frame() -> PixelRect {
    PixelRect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    }
}

// Fills that reach past the clip box on both sides: a rounded fill whose
// middle rows start at the box's top and whose lower corners lie inside it,
// a rounded gradient off the pixel grid and a rounded radial gradient. With
// `clipped` false the box does not clip them.
#[composable]
fn Clipped(clipped: bool) {
    Box(
        Modifier::empty().fill_max_size().background(BACKGROUND),
        BoxSpec::default(),
        move || {
            let place = Modifier::empty()
                .offset(CLIP.x as f32, CLIP.y as f32)
                .size(Size::new(CLIP.width as f32, CLIP.height as f32));
            let place = if clipped {
                place.clip_to_bounds()
            } else {
                place
            };
            Box(place, BoxSpec::default(), || {
                Box(
                    Modifier::empty().fill_max_size().draw_behind(|scope| {
                        scope.draw_round_rect_at(
                            Rect {
                                x: -9.0,
                                y: -6.0,
                                width: 48.0,
                                height: 20.0,
                            },
                            Brush::solid(SOLID),
                            CornerRadii::uniform(6.0),
                        );
                        scope.draw_round_rect_at(
                            Rect {
                                x: -5.5,
                                y: 16.25,
                                width: 43.0,
                                height: 14.0,
                            },
                            gradient(),
                            CornerRadii::uniform(3.0),
                        );
                        // A brush whose rows differ across, which paints
                        // the fill pixel by pixel.
                        scope.draw_round_rect_at(
                            Rect {
                                x: -7.0,
                                y: 25.0,
                                width: 46.0,
                                height: 16.0,
                            },
                            Brush::radial_gradient(vec![TOP, BOTTOM], Point::new(16.0, 30.0), 20.0),
                            CornerRadii::uniform(5.0),
                        );
                    }),
                    BoxSpec::default(),
                    || {},
                );
            });
        },
    );
}

// Columns of `Narrow`: fills no pixel wide and one pixel wide, solid and of a
// gradient, and a gradient as wide as eight pixels whose first column lies as
// far into the dither pattern as the narrow gradient's column does.
const EMPTY_SOLID: u32 = 4;
const ONE_SOLID: u32 = 7;
const ONE_GRADIENT: u32 = 10;
const WIDE_GRADIENT: u32 = 18;
const EMPTY_GRADIENT: u32 = 30;
// The rows the narrow fills cover.
const NARROW_ROWS: std::ops::Range<u32> = 4..20;

#[composable]
fn Narrow() {
    Box(
        Modifier::empty().fill_max_size().background(BACKGROUND),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let column = |x: u32, width: f32| Rect {
                        x: x as f32,
                        y: NARROW_ROWS.start as f32,
                        width,
                        height: NARROW_ROWS.len() as f32,
                    };
                    scope.draw_rect_at(column(EMPTY_SOLID, 0.0), Brush::solid(SOLID));
                    scope.draw_rect_at(column(ONE_SOLID, 1.0), Brush::solid(SOLID));
                    scope.draw_rect_at(column(ONE_GRADIENT, 1.0), gradient());
                    scope.draw_rect_at(column(WIDE_GRADIENT, 8.0), gradient());
                    scope.draw_round_rect_at(
                        column(EMPTY_GRADIENT, 0.0),
                        gradient(),
                        CornerRadii::uniform(2.0),
                    );
                    // A fill whose last row ends at the last pixel of the
                    // picture, and so of the buffer that holds it whole.
                    scope.draw_round_rect_at(
                        Rect {
                            x: (WIDTH - 12) as f32,
                            y: (HEIGHT - 9) as f32,
                            width: 12.0,
                            height: 9.0,
                        },
                        gradient(),
                        CornerRadii::uniform(0.0),
                    );
                }),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

// Rounded fills off the pixel grid, with corners of no radius, unequal
// corners and corners wider than half the fill's height, through each row
// loop of a fill: opaque, blended, a gradient down the rows, one across the
// columns and a radial one.
#[composable]
fn Corners() {
    Box(
        Modifier::empty().fill_max_size().background(BACKGROUND),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    let unequal = |top_left, top_right, bottom_right, bottom_left| CornerRadii {
                        top_left,
                        top_right,
                        bottom_right,
                        bottom_left,
                    };
                    let shapes = [
                        (-4.4, 1.6, 21.7, 9.7, CornerRadii::uniform(4.5)),
                        (19.7, 2.2, 21.1, 7.3, CornerRadii::uniform(6.0)),
                        (43.5, 1.25, 23.0, 12.5, unequal(0.0, 7.5, 2.25, 5.0)),
                        (3.75, 15.5, 25.5, 14.25, unequal(11.0, 0.0, 9.0, 1.0)),
                        (31.2, 16.4, 28.9, 13.3, unequal(6.6, 3.1, 0.0, 13.0)),
                        (5.5, 33.3, 52.25, 12.6, CornerRadii::uniform(6.3)),
                    ];
                    let translucent = Color(SOLID.0, SOLID.1, SOLID.2, 0.5);
                    let radial =
                        Brush::radial_gradient(vec![TOP, BOTTOM], Point::new(30.0, 38.0), 24.0);
                    let brushes = [
                        Brush::solid(SOLID),
                        Brush::solid(translucent),
                        gradient(),
                        radial.clone(),
                        Brush::horizontal_gradient(vec![TOP, BOTTOM], 31.0, 60.0),
                        radial,
                    ];
                    for ((x, y, width, height, radii), brush) in shapes.into_iter().zip(brushes) {
                        scope.draw_round_rect_at(
                            Rect {
                                x,
                                y,
                                width,
                                height,
                            },
                            brush,
                            radii,
                        );
                    }
                }),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn shell(content: impl FnMut() + 'static) -> AppShell<PixelsRenderer> {
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        content,
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
        1.0,
    );
    shell.update();
    shell
}

#[derive(Clone, Copy, Debug)]
enum Format {
    Rgba,
    Rgb565(Rgb565Order),
}

const FORMATS: [Format; 3] = [
    Format::Rgba,
    Format::Rgb565(Rgb565Order::LittleEndian),
    Format::Rgb565(Rgb565Order::BigEndian),
];

// What the buffers hold before a drawing. The background of each picture must
// paint it over.
const STALE: u8 = 0xa5;

// The pixels of `area` of the picture in `format`, a value a pixel: the
// RGBA bytes in native order, or the 16-bit pixel as stored.
fn draw(renderer: &PixelsRenderer, picture: &Picture, format: Format, area: PixelRect) -> Vec<u32> {
    let len = area.width as usize * area.height as usize;
    match format {
        Format::Rgba => {
            let mut bytes = vec![STALE; len * 4];
            renderer.draw_picture_area(picture, area, &mut bytes);
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&pixel| u32::from_ne_bytes(pixel))
                .collect()
        }
        Format::Rgb565(order) => {
            let mut words = vec![u16::from_ne_bytes([STALE; 2]); len];
            renderer.draw_picture_area_rgb565(picture, area, &mut words, order);
            words.into_iter().map(u32::from).collect()
        }
    }
}

// The whole picture of `shell` in `format`, drawn at once, and drawn again a
// pixel at a time into the same places.
fn pictures(shell: &mut AppShell<PixelsRenderer>, format: Format) -> (Vec<u32>, Vec<u32>) {
    shell.primary().with_renderer(|renderer| {
        let mut picture = Picture::default();
        renderer.update_picture(&mut picture, WIDTH, HEIGHT, 1.0, &mut Vec::new());
        let whole = draw(renderer, &picture, format, frame());
        let by_pixel = (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .map(|(x, y)| {
                let area = PixelRect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                draw(renderer, &picture, format, area)[0]
            })
            .collect();
        (whole, by_pixel)
    })
}

// The whole picture of `shell` in `format`, drawn a column at a time into
// the same places: each row of a fill then takes its run within one
// column, which tests that pixel's centre against the shape.
fn by_columns(shell: &mut AppShell<PixelsRenderer>, format: Format) -> Vec<u32> {
    shell.primary().with_renderer(|renderer| {
        let mut picture = Picture::default();
        renderer.update_picture(&mut picture, WIDTH, HEIGHT, 1.0, &mut Vec::new());
        let columns: Vec<Vec<u32>> = (0..WIDTH)
            .map(|x| {
                let column = PixelRect {
                    x,
                    y: 0,
                    width: 1,
                    height: HEIGHT,
                };
                draw(renderer, &picture, format, column)
            })
            .collect();
        (0..HEIGHT as usize)
            .flat_map(|y| columns.iter().map(move |column| column[y]))
            .collect()
    })
}

const fn color([red, green, blue]: [u8; 3]) -> Color {
    Color::from_rgb_u8(red, green, blue)
}

// The value the opaque color of `bytes` takes as a pixel of `format`.
fn opaque([red, green, blue]: [u8; 3], format: Format) -> u32 {
    match format {
        Format::Rgba => u32::from_ne_bytes([red, green, blue, 255]),
        Format::Rgb565(order) => {
            let packed =
                (u16::from(red >> 3) << 11) | (u16::from(green >> 2) << 5) | u16::from(blue >> 3);
            u32::from(match order {
                Rgb565Order::LittleEndian => packed.to_le(),
                Rgb565Order::BigEndian => packed.to_be(),
            })
        }
    }
}

fn at(pixels: &[u32], x: u32, y: u32) -> u32 {
    pixels[(y * WIDTH + x) as usize]
}

fn inside_clip(x: u32, y: u32) -> bool {
    (CLIP.x..CLIP.x + CLIP.width).contains(&x) && (CLIP.y..CLIP.y + CLIP.height).contains(&y)
}

#[test]
fn a_clip_that_cuts_a_fill_s_rows_keeps_the_pixels_the_fill_paints_inside_it() {
    let mut clipped = shell(|| Clipped(true));
    let mut open = shell(|| Clipped(false));
    for format in FORMATS {
        let (clipped_whole, clipped_by_pixel) = pictures(&mut clipped, format);
        let (open_whole, _) = pictures(&mut open, format);
        assert_eq!(
            clipped_whole, clipped_by_pixel,
            "{format:?}: the clipped fills drawn whole differ from them drawn a pixel at a time"
        );
        let background = opaque(BACKGROUND_BYTES, format);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let expected = if inside_clip(x, y) {
                    at(&open_whole, x, y)
                } else {
                    background
                };
                assert_eq!(
                    at(&clipped_whole, x, y),
                    expected,
                    "{format:?}: pixel ({x}, {y}) of the clipped fills"
                );
            }
        }
        // The fills reach both sides of the clip in the rows they cover.
        for (x, y) in [
            (CLIP.x, 10),
            (CLIP.x + CLIP.width - 1, 10),
            (CLIP.x, 30),
            (CLIP.x + CLIP.width - 1, 30),
        ] {
            assert_ne!(
                at(&clipped_whole, x, y),
                background,
                "{format:?}: the fill covers ({x}, {y}) at the clip's edge"
            );
        }
    }
}

#[test]
fn a_fill_no_pixel_wide_paints_nothing_and_one_a_pixel_wide_paints_its_column() {
    let mut narrow = shell(Narrow);
    for format in FORMATS {
        let (whole, by_pixel) = pictures(&mut narrow, format);
        assert_eq!(
            whole, by_pixel,
            "{format:?}: the narrow fills drawn whole differ from them drawn a pixel at a time"
        );
        let background = opaque(BACKGROUND_BYTES, format);
        let solid = opaque(SOLID_BYTES, format);
        for y in NARROW_ROWS {
            for x in [
                EMPTY_SOLID,
                ONE_SOLID - 1,
                ONE_SOLID + 1,
                ONE_GRADIENT + 1,
                EMPTY_GRADIENT,
            ] {
                assert_eq!(
                    at(&whole, x, y),
                    background,
                    "{format:?}: pixel ({x}, {y}) stays clear"
                );
            }
            assert_eq!(
                at(&whole, ONE_SOLID, y),
                solid,
                "{format:?}: the solid column at row {y}"
            );
            assert_eq!(
                at(&whole, ONE_GRADIENT, y),
                at(&whole, WIDE_GRADIENT, y),
                "{format:?}: the one-pixel gradient at row {y} takes the wide gradient's color"
            );
        }
    }
}

#[test]
fn a_fill_that_ends_at_the_buffer_s_last_pixel_paints_it() {
    let mut narrow = shell(Narrow);
    for format in FORMATS {
        let (whole, _) = pictures(&mut narrow, format);
        let last = whole.len() - 1;
        assert_ne!(
            whole[last],
            opaque(BACKGROUND_BYTES, format),
            "{format:?}: the fill paints the last pixel"
        );
        // The last pixel alone, into a buffer of one pixel.
        let alone = narrow.primary().with_renderer(|renderer| {
            let mut picture = Picture::default();
            renderer.update_picture(&mut picture, WIDTH, HEIGHT, 1.0, &mut Vec::new());
            let corner = PixelRect {
                x: WIDTH - 1,
                y: HEIGHT - 1,
                width: 1,
                height: 1,
            };
            draw(renderer, &picture, format, corner)
        });
        assert_eq!(
            alone,
            [whole[last]],
            "{format:?}: the last pixel drawn alone"
        );
        // The last row alone, into a buffer of one row.
        let row = narrow.primary().with_renderer(|renderer| {
            let mut picture = Picture::default();
            renderer.update_picture(&mut picture, WIDTH, HEIGHT, 1.0, &mut Vec::new());
            let bottom = PixelRect {
                x: 0,
                y: HEIGHT - 1,
                width: WIDTH,
                height: 1,
            };
            draw(renderer, &picture, format, bottom)
        });
        assert_eq!(
            row,
            whole[whole.len() - WIDTH as usize..],
            "{format:?}: the last row drawn alone"
        );
    }
}

#[test]
fn a_rounded_fill_s_rows_hold_the_pixels_whose_centres_it_covers() {
    let mut corners = shell(Corners);
    for format in FORMATS {
        let (whole, _) = pictures(&mut corners, format);
        let columns = by_columns(&mut corners, format);
        let differ: Vec<(usize, usize)> = (0..whole.len())
            .filter(|&at| whole[at] != columns[at])
            .map(|at| (at % WIDTH as usize, at / WIDTH as usize))
            .collect();
        assert_eq!(
            differ,
            [],
            "{format:?}: the pixels of the rounded fills drawn whole that differ from them drawn a column at a time"
        );
        let background = opaque(BACKGROUND_BYTES, format);
        for (x, y) in [(6, 6), (30, 5), (55, 7), (15, 22), (45, 22), (30, 39)] {
            assert_ne!(
                at(&whole, x, y),
                background,
                "{format:?}: a rounded fill covers ({x}, {y})"
            );
        }
    }
}

// A disc of `DISC` pixels a side.
const DISC: u32 = 20;

#[composable]
fn Disc() {
    Box(
        Modifier::empty().fill_max_size().background(BACKGROUND),
        BoxSpec::default(),
        || {
            Box(
                Modifier::empty()
                    .size(Size::new(DISC as f32, DISC as f32))
                    .background(SOLID)
                    .rounded_corners(DISC as f32 / 2.0),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn the_pixels_that_a_corner_cuts_take_a_share_of_the_fill() {
    let mut disc = shell(Disc);
    let (whole, by_pixel) = pictures(&mut disc, Format::Rgba);
    assert_eq!(whole, by_pixel);
    let radius = DISC as f32 / 2.0;
    let red = |x: u32, y: u32| f32::from(at(&whole, x, y).to_ne_bytes()[0]);
    let (outside, inside) = (f32::from(BACKGROUND_BYTES[0]), f32::from(SOLID_BYTES[0]));
    let mut shared = 0;
    for y in 0..DISC {
        for x in 0..DISC {
            let past = (x as f32 + 0.5 - radius).hypot(y as f32 + 0.5 - radius) - radius;
            let share = (red(x, y) - outside) / (inside - outside);
            if past <= -0.5 {
                assert_eq!(share, 1.0, "pixel ({x}, {y}) lies inside");
            } else if past >= 0.5 {
                assert_eq!(share, 0.0, "pixel ({x}, {y}) lies outside");
            } else {
                shared += usize::from(share > 0.0 && share < 1.0);
                assert_eq!(share > 0.5, past < 0.0, "pixel ({x}, {y}) is cut at {past}");
            }
            // The four quarters of a disc are alike.
            assert_eq!(red(x, y), red(DISC - 1 - x, y));
            assert_eq!(red(x, y), red(x, DISC - 1 - y));
        }
    }
    assert!(shared > 40, "{shared} pixels take a share");
}

// A rounded fill over the whole width of the picture, from `x` on for `width`.
#[composable]
fn Across(x: f32, width: f32) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .draw_behind(move |scope| {
                scope.draw_round_rect_at(
                    Rect {
                        x,
                        y: 4.0,
                        width,
                        height: 20.0,
                    },
                    Brush::solid(SOLID),
                    CornerRadii::uniform(5.0),
                );
            }),
        BoxSpec::default(),
        || {},
    );
}

#[test]
fn a_rounded_fill_that_ends_past_every_pixel_reaches_the_edge_of_the_picture() {
    let mut near = shell(|| Across(-100.0, 300.0));
    for (x, width) in [(-100.0, f32::INFINITY), (-1.0e30, 2.0e30)] {
        let mut far = shell(move || Across(x, width));
        for format in FORMATS {
            assert_eq!(
                pictures(&mut far, format).0,
                pictures(&mut near, format).0,
                "{format:?}: a fill from {x} on for {width}"
            );
        }
    }
}

// A disc: the x and the y of its centre, and its radius.
type Round = (f32, f32, f32);

#[composable]
fn Discs(discs: Vec<Round>) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .draw_behind(move |scope| {
                for &(x, y, radius) in &discs {
                    scope.draw_round_rect_at(
                        Rect {
                            x: x - radius,
                            y: y - radius,
                            width: 2.0 * radius,
                            height: 2.0 * radius,
                        },
                        Brush::solid(SOLID),
                        CornerRadii::uniform(radius),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}

// Asserts that `discs`, which lie apart, cover each pixel of the picture as
// far as the pixel lies in them.
fn assert_discs(discs: Vec<Round>) {
    let mut shell = shell({
        let discs = discs.clone();
        move || Discs(discs.clone())
    });
    let (whole, by_pixel) = pictures(&mut shell, Format::Rgba);
    assert_eq!(whole, by_pixel, "{discs:?}");
    let (outside, inside) = (f64::from(BACKGROUND_BYTES[0]), f64::from(SOLID_BYTES[0]));
    let mut cut = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (across, down) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let covers = |&(centre_x, centre_y, radius): &Round| {
                let (across, down) = (across - f64::from(centre_x), down - f64::from(centre_y));
                let radius = f64::from(radius);
                // The straight edges take a pixel whole or leave it. Of two
                // edges across from each other, the first takes a pixel whose
                // centre lies on it.
                let held = |past: f64| (-radius..radius).contains(&past);
                if !held(across) || !held(down) {
                    return 0.0;
                }
                let within = (radius + 0.5 - across.hypot(down)).clamp(0.0, 1.0);
                within * within * (3.0 - 2.0 * within)
            };
            let share = discs.iter().map(covers).fold(0.0, f64::max);
            let red = f64::from(at(&whole, x, y).to_ne_bytes()[0]);
            let expected = outside + (inside - outside) * share;
            assert!(
                (red - expected).abs() <= 2.0,
                "pixel ({x}, {y}) is {red}, {discs:?} say {expected}"
            );
            cut += usize::from(share > 0.0 && share < 1.0);
        }
    }
    assert!(cut > 40, "{cut} pixels take a share");
}

#[test]
fn a_corner_of_any_radius_cuts_the_pixels_on_its_arc() {
    let middle = (WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    for radius in [30.0_f32, 900.0, 1100.0, 5000.0] {
        // The middle of the arc of each corner lies in the middle of the
        // picture.
        let past = (radius * std::f32::consts::FRAC_1_SQRT_2).floor();
        for (right, down) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            assert_discs(vec![(
                middle.0 + right * past,
                middle.1 + down * past,
                radius,
            )]);
        }
    }
}

#[test]
fn a_corner_at_any_part_of_a_pixel_cuts_the_pixels_on_its_arc() {
    // Each disc lies at another part of a pixel.
    for radius in [1.5, 2.0, 4.0] {
        let discs = (0..6 * 4).map(|place| {
            let (column, row) = ((place % 6) as f32, (place / 6) as f32);
            let part = place as f32 / 24.0;
            (5.0 + column * 10.0 + part, 6.0 + row * 11.0 - part, radius)
        });
        assert_discs(discs.collect());
    }
}

// Rounded fills of `brush`, each with its rect and its radii, over black.
#[composable]
fn Fills(fills: Vec<(Rect, CornerRadii)>, brush: Brush) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color::BLACK)
            .draw_behind(move |scope| {
                for &(rect, radii) in &fills {
                    scope.draw_round_rect_at(rect, brush.clone(), radii);
                }
            }),
        BoxSpec::default(),
        || {},
    );
}

fn fills(fills: Vec<(Rect, CornerRadii)>, brush: Brush) -> AppShell<PixelsRenderer> {
    shell(move || Fills(fills.clone(), brush.clone()))
}

const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn a_gradient_paints_no_pixel_that_a_solid_fill_leaves() {
    // The first two hold the centre of no row and of no column.
    let shapes = vec![
        (rect(2.0, 2.75, 10.0, 0.5), CornerRadii::uniform(0.25)),
        (rect(20.75, 2.0, 0.5, 10.0), CornerRadii::uniform(0.25)),
        (rect(30.7, 3.6, 20.7, 9.8), CornerRadii::uniform(3.0)),
        (rect(3.3, 20.3, 30.3, 20.3), CornerRadii::uniform(10.0)),
    ];
    let half = |color: Color| Color(color.0, color.1, color.2, 0.5);
    let colors = || vec![half(TOP), half(BOTTOM)];
    let brushes = [
        Brush::radial_gradient(vec![TOP, BOTTOM], Point::new(20.0, 20.0), 30.0),
        Brush::radial_gradient(colors(), Point::new(20.0, 20.0), 30.0),
        Brush::horizontal_gradient(vec![TOP, BOTTOM], 0.0, 60.0),
        Brush::horizontal_gradient(colors(), 0.0, 60.0),
        Brush::vertical_gradient(vec![TOP, BOTTOM], 0.0, 48.0),
        Brush::vertical_gradient(colors(), 0.0, 48.0),
    ];
    let mut solid = fills(shapes.clone(), Brush::solid(Color::WHITE));
    let mut gradients = brushes.map(|brush| fills(shapes.clone(), brush));
    for format in FORMATS {
        let (solid, _) = pictures(&mut solid, format);
        let black = opaque([0; 3], format);
        for (place, gradient) in gradients.iter_mut().enumerate() {
            let (whole, by_pixel) = pictures(gradient, format);
            assert_eq!(whole, by_pixel, "{format:?}: gradient {place}");
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    assert!(
                        at(&solid, x, y) != black || at(&whole, x, y) == black,
                        "{format:?}: gradient {place} paints ({x}, {y}), a solid leaves it"
                    );
                }
            }
        }
    }
}

#[test]
fn a_pixel_drawn_alone_beside_a_fill_with_uneven_corners_takes_what_lies_below() {
    let corners = |top_left, top_right, bottom_right, bottom_left| CornerRadii {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    };
    // One straight side of each fill passes the centre of a row or a column of
    // pixels, first the left one, then the top, the right and the bottom one.
    let shapes = vec![
        (rect(4.75, 4.0, 10.0, 10.0), corners(1.0, 4.0, 1.0, 1.0)),
        (rect(24.0, 4.75, 10.0, 10.0), corners(1.0, 1.0, 1.0, 4.0)),
        (rect(44.0, 4.0, 10.25, 10.0), corners(4.0, 1.0, 1.0, 1.0)),
        (rect(4.0, 24.0, 10.0, 10.25), corners(1.0, 4.0, 1.0, 1.0)),
        (rect(24.75, 24.75, 10.5, 10.5), corners(4.0, 1.0, 4.0, 1.0)),
    ];
    let mut uneven = fills(shapes, Brush::solid(SOLID));
    for format in FORMATS {
        let (whole, by_pixel) = pictures(&mut uneven, format);
        assert_eq!(whole, by_pixel, "{format:?}");
    }
}

#[test]
fn two_fills_that_meet_paint_each_pixel_along_their_edge_once() {
    let white = Brush::solid(Color(1.0, 1.0, 1.0, 0.5));
    let radii = CornerRadii::uniform(1.0);
    // The centre of a pixel lies on the edge, and half of a step of the
    // renderer's edges past and before it.
    for edge in [10.5, 10.500_976_6, 10.499_023_4, 10.498_046_9] {
        let shapes = vec![
            (rect(0.0, 0.0, edge, 8.0), radii),
            (rect(edge, 0.0, 21.0 - edge, 8.0), radii),
            (rect(30.0, 0.0, 8.0, edge), radii),
            (rect(30.0, edge, 8.0, 21.0 - edge), radii),
        ];
        let mut pair = fills(shapes, white.clone());
        for format in FORMATS {
            let (whole, by_pixel) = pictures(&mut pair, format);
            assert_eq!(whole, by_pixel, "{format:?}: an edge at {edge}");
            let once = at(&whole, 4, 4);
            assert_ne!(once, opaque([0; 3], format));
            for along in 1..20 {
                for (x, y) in [(along, 4), (34, along)] {
                    assert_eq!(
                        at(&whole, x, y),
                        once,
                        "{format:?}: pixel ({x}, {y}) by an edge at {edge}"
                    );
                }
            }
        }
    }
}
