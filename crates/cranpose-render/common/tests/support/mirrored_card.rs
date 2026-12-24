// A layer mirrored about the middle of the window draws its picture the
// other way round, and a tap finds its parts where they are drawn. Each
// renderer runs these checks through its own frames.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_ui::{Box, BoxSpec, Color, Modifier, RoundedCornerShape, Text, text::TextStyle};
use cranpose_ui_graphics::{GraphicsLayer, LayerShape, Point, Rect};

// The scales of the card's layer on x and on y.
type Scale = MutableState<(f32, f32)>;

pub(crate) const WIDTH: u32 = 160;
pub(crate) const HEIGHT: u32 = 120;

// The card lies around the middle of the window.
const CARD: Rect = Rect {
    x: 20.0,
    y: 15.0,
    width: 120.0,
    height: 90.0,
};
const BUTTON: Rect = Rect {
    x: 88.0,
    y: 10.0,
    width: 20.0,
    height: 14.0,
};
// How far a channel may lie off where a surface is sampled.
const TOLERANCE: u8 = 3;

fn part(at: Rect) -> Modifier {
    Modifier::empty()
        .offset(at.x, at.y)
        .size_points(at.width, at.height)
}

fn compose_card(scale: Scale, taps: Rc<Cell<u32>>) {
    let mirrored = part(CARD).graphics_layer(move || {
        let (scale_x, scale_y) = scale.value();
        GraphicsLayer {
            scale_x,
            scale_y,
            ..Default::default()
        }
    });
    Box(mirrored, BoxSpec::default(), move || {
        let plate = RoundedCornerShape::new(14.0, 2.0, 8.0, 0.0);
        Box(
            part(Rect {
                x: 10.0,
                y: 8.0,
                width: 46.0,
                height: 28.0,
            })
            .drop_shadow(LayerShape::Rounded(plate), |shadow| {
                shadow.radius = 6.0;
                shadow.offset = Point::new(5.0, 3.0);
                shadow.color = Color::BLACK;
            })
            .background(Color::from_rgb_u8(240, 200, 90))
            .border(3.0, Color::from_rgb_u8(20, 60, 200), plate),
            BoxSpec::default(),
            || {},
        );
        Text(
            "Far left",
            Modifier::empty().offset(12.0, 52.0),
            TextStyle::default(),
        );
        let taps = Rc::clone(&taps);
        Box(
            part(BUTTON)
                .background(Color::from_rgb_u8(200, 30, 30))
                .clickable(move |_| taps.set(taps.get() + 1)),
            BoxSpec::default(),
            || {},
        );
    });
}

fn turned_round(picture: &[u8], (scale_x, scale_y): (f32, f32)) -> Vec<u8> {
    let (width, height) = (WIDTH as usize, HEIGHT as usize);
    let pixels = picture.as_chunks::<4>().0;
    let from = |at: usize, size: usize, scale: f32| if scale < 0.0 { size - 1 - at } else { at };
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixels[from(y, height, scale_y) * width + from(x, width, scale_x)])
        .collect()
}

// How far the channel of two pictures of this width that differs the most is
// apart, and where it lies.
pub(crate) fn furthest_apart(one: &[u8], other: &[u8], width: u32) -> (u8, u32, u32) {
    let apart = |index: usize| one[index].abs_diff(other[index]);
    let worst = (0..one.len()).max_by_key(|&index| apart(index));
    let index = worst.expect("a picture has pixels");
    let pixel = u32::try_from(index / 4).expect("a small picture");
    (apart(index), pixel % width, pixel / width)
}

fn tap<R: Renderer>(shell: &mut AppShell<R>, x: f32, y: f32)
where
    R::Error: std::fmt::Debug,
{
    shell.set_cursor(x, y);
    shell.pointer_pressed();
    shell.pointer_released();
    shell.update();
}

pub(crate) fn mirrored_layer_draws_and_hits_the_other_way_round<R: Renderer>(
    renderer: R,
    picture: impl Fn(&mut AppShell<R>) -> Vec<u8>,
) where
    R::Error: std::fmt::Debug,
{
    let taps = Rc::new(Cell::new(0));
    let installed: Rc<Cell<Option<Scale>>> = Rc::default();
    let (counted, install) = (Rc::clone(&taps), Rc::clone(&installed));
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let scale = rememberMutableStateOf(|| (1.0f32, 1.0f32));
            install.set(Some(scale));
            let taps = Rc::clone(&counted);
            Box(
                Modifier::empty().fill_max_size().background(Color::WHITE),
                BoxSpec::default(),
                move || compose_card(scale, Rc::clone(&taps)),
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    shell.update();
    let plain = picture(&mut shell);
    let scale = installed.get().expect("the card was composed");
    let mirrors = [(-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)];
    for mirror in mirrors {
        scale.set(mirror);
        shell.update();
        shell.update();
        let (apart, x, y) =
            furthest_apart(&picture(&mut shell), &turned_round(&plain, mirror), WIDTH);
        assert!(
            apart <= TOLERANCE,
            "a layer scaled by {mirror:?} is {apart} off its turned picture at ({x}, {y})"
        );
    }
    // After the pictures, because a tapped button looks different.
    let middle = Point::new(
        BUTTON.x + 0.5 * (BUTTON.width - CARD.width),
        BUTTON.y + 0.5 * (BUTTON.height - CARD.height),
    );
    let centre = Point::new(0.5 * WIDTH as f32, 0.5 * HEIGHT as f32);
    for (scale_x, scale_y) in mirrors {
        scale.set((scale_x, scale_y));
        shell.update();
        taps.set(0);
        tap(&mut shell, centre.x + middle.x, centre.y + middle.y);
        assert_eq!(
            taps.get(),
            0,
            "a layer scaled by {scale_x}, {scale_y} takes a tap where its button is not"
        );
        tap(
            &mut shell,
            centre.x + scale_x * middle.x,
            centre.y + scale_y * middle.y,
        );
        assert_eq!(
            taps.get(),
            1,
            "a layer scaled by {scale_x}, {scale_y} takes no tap on its button"
        );
    }
}
