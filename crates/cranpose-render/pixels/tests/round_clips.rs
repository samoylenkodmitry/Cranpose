// A layer whose clip has round corners cuts all that it draws, its own
// content and the layers in it: a pixel shows what the layer shows with a plain
// clip where the round box covers it, what lies under the layer where it does
// not, and a share of both where the arc of a corner crosses it.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_pixels::{
    Picture, PixelRect, PixelsRenderer,
    sprites::{SPRITE_FLOATS, SpriteFrame, SpriteKind, field},
};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, GraphicsLayer, ImageBitmap, Modifier, ScrollState, Text,
    TextStyle,
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, LayerShape, Rect, RoundedCornerShape, whole,
};

#[path = "support/kept_frames.rs"]
mod kept_frames;

use kept_frames::KeptFrames;

const SIZE: (u32, u32) = (200, 160);
const CARD: Rect = Rect {
    x: 24.0,
    y: 16.0,
    width: 120.0,
    height: 96.0,
};
// A card within the card, whose corners cut its content too.
const INNER: Rect = Rect {
    x: 8.0,
    y: 4.0,
    width: 112.0,
    height: 60.0,
};
const RADII: CornerRadii = CornerRadii {
    top_left: 32.0,
    top_right: 12.0,
    bottom_right: 48.0,
    bottom_left: 0.0,
};
const INNER_RADIUS: f32 = 20.0;

// How the cards cut their content.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Corners {
    Round,
    Plain,
    // The card within the card does not draw.
    NoInner,
    // Nothing of the cards draws.
    NoCards,
}

fn clip_to(radii: CornerRadii, corners: Corners) -> GraphicsLayer {
    let shape = match corners {
        Corners::Round => LayerShape::Rounded(RoundedCornerShape::with_radii(radii)),
        Corners::Plain | Corners::NoInner | Corners::NoCards => LayerShape::Rectangle,
    };
    GraphicsLayer {
        shape,
        clip: true,
        ..Default::default()
    }
}

fn checker() -> ImageBitmap {
    let pixels = (0..64_u32)
        .flat_map(|at| match (at / 8 + at % 8) % 2 {
            0 => [250, 90, 40, 255],
            _ => [30, 60, 200, 255],
        })
        .collect();
    ImageBitmap::from_rgba8(8, 8, pixels).expect("a checkered image")
}

fn at(rect: Rect) -> Modifier {
    Modifier::empty()
        .offset(rect.x, rect.y)
        .size_points(rect.width, rect.height)
}

#[composable]
fn Cards(corners: Corners, step: MutableState<u32>) {
    if corners == Corners::NoCards {
        return;
    }
    let image = checker();
    Box(
        at(CARD)
            .graphics_layer_value(clip_to(RADII, corners))
            .draw_behind(move |scope| {
                let size = scope.size();
                scope.draw_image_at(Rect::from_size(size), image.clone(), 1.0, None);
            }),
        BoxSpec::default(),
        move || {
            if corners == Corners::NoInner {
                return;
            }
            Box(
                at(INNER)
                    .graphics_layer_value(clip_to(CornerRadii::uniform(INNER_RADIUS), corners))
                    .background(Color(0.1, 0.6, 0.3, 1.0)),
                BoxSpec::default(),
                move || {
                    let mark = Color(0.9, 0.9, 0.1 * (step.value() % 10) as f32, 1.0);
                    Box(
                        at(Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 56.0,
                            height: 60.0,
                        })
                        .background(mark),
                        BoxSpec::default(),
                        || {},
                    );
                    Text(
                        "WWWWWWWW\nWWWWWWWW\nWWWWWWWW",
                        Modifier::empty(),
                        TextStyle::default(),
                    );
                },
            );
        },
    );
}

fn shell_of(
    scale: f32,
    content: impl Fn(MutableState<u32>) + Clone + 'static,
) -> (AppShell<PixelsRenderer>, MutableState<u32>) {
    let installed: Rc<Cell<Option<MutableState<u32>>>> = Rc::default();
    let install = Rc::clone(&installed);
    let (width, height) = SIZE;
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || {
            let step = rememberMutableStateOf(|| 0_u32);
            install.set(Some(step));
            let content = content.clone();
            Box(
                Modifier::empty().fill_max_size().draw_behind(|scope| {
                    scope.draw_rect(Brush::linear_gradient(vec![
                        Color(1.0, 1.0, 1.0, 1.0),
                        Color(0.5, 0.7, 0.9, 1.0),
                    ]));
                }),
                BoxSpec::default(),
                move || content(step),
            );
        },
        window(scale),
        (width as f32, height as f32),
        scale,
    );
    shell.update();
    let step = installed.get().expect("the content was composed");
    (shell, step)
}

fn picture(shell: &mut AppShell<PixelsRenderer>, scale: f32) -> Vec<[u8; 4]> {
    let (width, height) = window(scale);
    let mut frame = vec![[0_u8; 4]; (width * height) as usize];
    shell.primary().with_renderer(|renderer| {
        renderer.draw_scaled(frame.as_flattened_mut(), width, height, scale);
    });
    frame
}

// The window of `SIZE` points, in pixels at `scale`.
fn window(scale: f32) -> (u32, u32) {
    let (width, height) = SIZE;
    let pixels = |points: u32| whole::to_i32(points as f32 * scale).cast_unsigned();
    (pixels(width), pixels(height))
}

fn picture_of(corners: Corners, scale: f32) -> Vec<[u8; 4]> {
    let (mut shell, _) = shell_of(scale, move |step| Cards(corners, step));
    picture(&mut shell, scale)
}

// The share of the pixel (`x`, `y`) at `scale` that `rect` with the corners
// `radii` covers: a smooth step across the pixel that an arc crosses.
fn share(rect: Rect, radii: CornerRadii, scale: f32, (x, y): (u32, u32)) -> f32 {
    let (left, top) = (
        x as f32 + 0.5 - rect.x * scale,
        y as f32 + 0.5 - rect.y * scale,
    );
    let (right, bottom) = (rect.width * scale - left, rect.height * scale - top);
    if [left, top, right, bottom]
        .into_iter()
        .any(|edge| edge < 0.0)
    {
        return 0.0;
    }
    let corner = |across: f32, down: f32, radius: f32| {
        let (across, down) = (radius * scale - across, radius * scale - down);
        if across <= 0.0 || down <= 0.0 {
            return 1.0;
        }
        let inside = (radius * scale - across.hypot(down) + 0.5).clamp(0.0, 1.0);
        inside * inside * (3.0 - 2.0 * inside)
    };
    corner(left, top, radii.top_left)
        .min(corner(right, top, radii.top_right))
        .min(corner(right, bottom, radii.bottom_right))
        .min(corner(left, bottom, radii.bottom_left))
}

#[test]
fn round_corners_cut_the_image_the_text_and_the_cards_of_a_layer() {
    for scale in [1.0, 1.5, 2.0] {
        let [round, plain, bare, under] = [
            Corners::Round,
            Corners::Plain,
            Corners::NoInner,
            Corners::NoCards,
        ]
        .map(|by| picture_of(by, scale));
        let inner = INNER.translate(CARD.x, CARD.y);
        let (width, height) = window(scale);
        let (mut cut, mut crossed) = (0, 0);
        for (index, place) in (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .enumerate()
        {
            let shown = round[index];
            let of_card = share(CARD, RADII, scale, place);
            let of_inner = share(inner, CornerRadii::uniform(INNER_RADIUS), scale, place);
            for channel in 0..3 {
                let at = |picture: &[[u8; 4]]| f32::from(picture[index][channel]);
                let content = at(&bare) + (at(&plain) - at(&bare)) * of_inner;
                let expected = at(&under) + (content - at(&under)) * of_card;
                assert!(
                    (f32::from(shown[channel]) - expected).abs() <= 4.0,
                    "scale {scale}: the pixel {place:?} shows {shown:?} and not {expected} in \
                     channel {channel}"
                );
            }
            cut += u32::from(of_card == 0.0 && plain[index] != under[index]);
            crossed += u32::from([of_card, of_inner].iter().any(|&of| of > 0.0 && of < 1.0));
        }
        assert!(cut > 300, "scale {scale}: the corners cut {cut} pixels");
        assert!(
            crossed > 60,
            "scale {scale}: the arcs cross {crossed} pixels"
        );
    }
}

#[test]
fn a_solid_image_in_a_round_clip_covers_what_a_rounded_background_covers() {
    let color = [40, 90, 160, 255];
    let image = ImageBitmap::from_rgba8(1, 1, color.to_vec()).expect("a solid image");
    let radii = CornerRadii::uniform(18.0);
    for (scale, moved) in [(1.0, 0.4), (1.0, 0.7), (1.5, 0.3), (2.0, 0.3)] {
        let place = CARD.translate(moved, moved);
        let filled = image.clone();
        let (mut clipped, _) = shell_of(scale, move |_| {
            let image = filled.clone();
            Box(
                at(place)
                    .graphics_layer_value(clip_to(radii, Corners::Round))
                    .draw_behind(move |scope| {
                        let size = scope.size();
                        scope.draw_image_at(Rect::from_size(size), image.clone(), 1.0, None);
                    }),
                BoxSpec::default(),
                || {},
            );
        });
        let (mut rounded, _) = shell_of(scale, move |_| {
            Box(
                at(place)
                    .background(Color::from_rgb_u8(40, 90, 160))
                    .rounded_corners(18.0),
                BoxSpec::default(),
                || {},
            );
        });
        assert!(
            picture(&mut clipped, scale) == picture(&mut rounded, scale),
            "scale {scale}, moved by {moved}"
        );
    }
}

// A column that scrolls within a card, and scrolls cards of its own. What lies
// under the card changes too.
#[composable]
fn ScrolledCards(scroll: ScrollState, step: MutableState<u32>) {
    let shade = 0.1 * (step.value() % 10) as f32;
    Box(
        at(CARD).background(Color(shade, 0.2, 1.0 - shade, 1.0)),
        BoxSpec::default(),
        || {},
    );
    Column(
        at(CARD)
            .graphics_layer_value(clip_to(RADII, Corners::Round))
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || {
            for row in 0..8_u32 {
                let shade = 0.1 * row as f32;
                let count = if row == 1 { step.value() } else { row };
                Box(
                    Modifier::empty()
                        .size_points(120.0, 30.0)
                        .graphics_layer_value(clip_to(CornerRadii::uniform(12.0), Corners::Round))
                        .background(Color(1.0 - shade, 0.4, shade, 1.0)),
                    BoxSpec::default(),
                    move || {
                        Text(
                            format!("{count} WWWWWWWWWW"),
                            Modifier::empty(),
                            TextStyle::default(),
                        );
                    },
                );
            }
        },
    );
}

#[test]
fn a_kept_picture_follows_what_moves_and_changes_within_round_corners() {
    for scale in [1.0, 1.5] {
        let scrolls: Rc<Cell<Option<ScrollState>>> = Rc::default();
        let install = Rc::clone(&scrolls);
        let (mut shell, step) = shell_of(scale, move |step| {
            let scroll = cranpose_core::remember(|| ScrollState::new(0.0)).with(|state| *state);
            install.set(Some(scroll));
            ScrolledCards(scroll, step);
        });
        let scroll = scrolls.get().expect("the column was composed");
        KeptFrames::new(window(scale), scale).check(&mut shell, (24, 1), |now| match now % 3 {
            0 => step.set(now),
            1 => {
                scroll.dispatch_raw_delta(3.0);
            }
            _ => {
                scroll.dispatch_raw_delta(2.5);
                step.set(now);
            }
        });
    }
}

// Compares `shell` drawn whole with the same picture drawn in areas of `side`
// pixels, each over pixels that hold something else.
fn check_small_areas(shell: &mut AppShell<PixelsRenderer>, side: u32) {
    let whole = picture(shell, 1.0);
    let (width, height) = SIZE;
    shell.primary().with_renderer(|renderer| {
        let mut held = Picture::default();
        renderer.update_picture(&mut held, width, height, 1.0, &mut Vec::new());
        let mut pixels = vec![[0_u8; 4]; (side * side) as usize];
        for (x, y) in (0..height / side)
            .flat_map(|row| (0..width / side).map(move |column| (column * side, row * side)))
        {
            let area = PixelRect {
                x,
                y,
                width: side,
                height: side,
            };
            pixels.fill([9; 4]);
            renderer.draw_picture_area(&held, area, pixels.as_flattened_mut());
            let places = (y..y + side).flat_map(|y| (x..x + side).map(move |x| (x, y)));
            for (pixel, (x, y)) in pixels.iter().zip(places) {
                assert_eq!(
                    *pixel,
                    whole[(y * width + x) as usize],
                    "the pixel ({x}, {y})"
                );
            }
        }
    });
}

#[test]
fn a_picture_drawn_in_small_areas_keeps_what_lies_under_the_corners() {
    // Small enough that an opaque item covers an area which its corners cut.
    let side = 5;
    let (mut shell, _) = shell_of(1.0, |step| Cards(Corners::Round, step));
    check_small_areas(&mut shell, side);
    // The content covers areas that only the corners of the outer card cut.
    let (mut shell, _) = shell_of(1.0, |_| {
        Box(
            at(CARD).graphics_layer_value(clip_to(RADII, Corners::Round)),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .fill_max_size()
                        .graphics_layer_value(clip_to(CornerRadii::uniform(4.0), Corners::Round))
                        .background(Color::BLACK),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    check_small_areas(&mut shell, side);
}

#[test]
fn a_rounded_fill_between_two_pixels_leaves_the_row_it_does_not_paint() {
    let (mut shell, _) = shell_of(1.0, |_| {
        Box(
            Modifier::empty().fill_max_size().draw_behind(|scope| {
                scope.draw_round_rect_at(
                    CARD.translate(0.7, 0.7),
                    Brush::solid(Color::BLACK),
                    CornerRadii::uniform(12.0),
                );
            }),
            BoxSpec::default(),
            || {},
        );
    });
    check_small_areas(&mut shell, 1);
}

#[test]
fn a_layer_turned_with_its_round_clip_keeps_its_corners() {
    let turned = |corners: Corners| {
        let (mut shell, _) = shell_of(1.0, move |_| {
            Box(
                at(CARD).graphics_layer_value(GraphicsLayer {
                    rotation_z: 180.0,
                    ..clip_to(RADII, corners)
                }),
                BoxSpec::default(),
                || {
                    Box(
                        Modifier::empty().fill_max_size().background(Color::BLACK),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
        picture(&mut shell, 1.0)
    };
    let (round, plain) = (turned(Corners::Round), turned(Corners::Plain));
    // The corner with the largest radius lies at the top left now.
    let near_corner = |inside: f32| {
        let pixel = |place: f32| whole::to_i32(place).cast_unsigned();
        let (x, y) = (pixel(CARD.x + inside), pixel(CARD.y + inside));
        (y * SIZE.0 + x) as usize
    };
    assert_eq!(plain[near_corner(6.0)], [0, 0, 0, 255], "a plain corner");
    assert_ne!(round[near_corner(6.0)], [0, 0, 0, 255], "a round corner");
    assert_eq!(round[near_corner(24.0)], [0, 0, 0, 255], "inside it");
}

#[test]
fn a_sprite_of_an_image_holds_the_corners_that_cut_it() {
    let (mut shell, _) = shell_of(1.0, |step| Cards(Corners::Round, step));
    let mut frame = SpriteFrame::default();
    let (width, height) = SIZE;
    shell
        .primary()
        .with_renderer(|renderer| renderer.compose_sprites(&mut frame, width, height, 1.0));
    let sprite = frame
        .sprites()
        .as_chunks::<SPRITE_FLOATS>()
        .0
        .iter()
        .find(|sprite| whole::to_i32(sprite[field::KIND]) == SpriteKind::Texture as i32)
        .expect("the image is a texture");
    let id = whole::to_i32(sprite[field::KIND + 1]).cast_unsigned();
    let texture = frame.uploads().iter().find(|upload| upload.id == id);
    let texture = texture.expect("its pixels came with the frame");
    let alpha = |x: u32, y: u32| texture.pixels[((y * texture.width + x) * 4 + 3) as usize];
    let (right, bottom) = (texture.width - 1, texture.height - 1);
    assert_eq!(
        [alpha(0, 0), alpha(right, 0), alpha(right, bottom)],
        [0; 3],
        "the round corners"
    );
    assert_eq!(
        [alpha(0, bottom), alpha(60, 48)],
        [255; 2],
        "the plain corner and the middle"
    );
}
