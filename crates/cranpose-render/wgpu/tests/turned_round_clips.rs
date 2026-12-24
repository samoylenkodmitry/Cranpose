// A layer that turns or mirrors cuts its content by its own round corners,
// each with its own radius, and every edge blends over one pixel.

use std::{cell::Cell, f32::consts::PI, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_ui::{Box, BoxSpec, Color, Modifier};
use cranpose_ui_graphics::{GraphicsLayer, LayerShape, RoundedCornerShape};

use crate::support;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 260;
const PHOTO: (f32, f32) = (160.0, 100.0);
const MIDDLE: (f32, f32) = (160.0, 130.0);
// Top left, top right, bottom right, bottom left.
const RADII: [f32; 4] = [0.0, 40.0, 6.0, 20.0];
// How far the ink of a pixel may lie off, of 255.
const TOLERANCE: f32 = 6.0;

// Black content on white, so that a channel tells the share of the content.
#[expect(non_snake_case, reason = "a composable")]
fn Photo(shown: MutableState<GraphicsLayer>) {
    let layer = Modifier::empty()
        .offset(MIDDLE.0 - 0.5 * PHOTO.0, MIDDLE.1 - 0.5 * PHOTO.1)
        .size_points(PHOTO.0, PHOTO.1)
        .graphics_layer(move || shown.value());
    Box(layer, BoxSpec::default(), || {
        Box(
            Modifier::empty().fill_max_size().background(Color::BLACK),
            BoxSpec::default(),
            || {},
        );
    });
}

// The share of the pixel at `x`, `y` that the photo covers, which `turn`
// degrees and the signs of `scale` place.
fn share(x: usize, y: usize, scale: (f32, f32), turn: f32) -> f32 {
    let (x, y) = (x as f32 + 0.5 - MIDDLE.0, y as f32 + 0.5 - MIDDLE.1);
    let (sin, cos) = (turn * PI / 180.0).sin_cos();
    let right = (x * cos + y * sin) * scale.0;
    let down = (y * cos - x * sin) * scale.1;
    let radius = match (right > 0.0, down > 0.0) {
        (false, false) => RADII[0],
        (true, false) => RADII[1],
        (true, true) => RADII[2],
        (false, true) => RADII[3],
    };
    let across = right.abs() - 0.5 * PHOTO.0 + radius;
    let along = down.abs() - 0.5 * PHOTO.1 + radius;
    let outside = across.max(0.0).hypot(along.max(0.0)) + across.max(along).min(0.0) - radius;
    (0.5 - outside).clamp(0.0, 1.0)
}

#[test]
fn a_turned_layer_cuts_its_content_by_its_own_corners() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let installed: Rc<Cell<Option<MutableState<GraphicsLayer>>>> = Rc::default();
    let install = Rc::clone(&installed);
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let shown = rememberMutableStateOf(GraphicsLayer::default);
            install.set(Some(shown));
            Box(
                Modifier::empty().fill_max_size().background(Color::WHITE),
                BoxSpec::default(),
                move || Photo(shown),
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    let shown = installed.get().expect("the photo was composed");

    let [top_left, top_right, bottom_right, bottom_left] = RADII;
    let corners = RoundedCornerShape::new(top_left, top_right, bottom_right, bottom_left);
    for (scale, turn) in [
        ((1.0, 1.0), 10.0),
        ((1.0, 1.0), 30.0),
        ((1.0, 1.0), 45.0),
        ((1.0, 1.0), 90.0),
        ((1.0, 1.0), 200.0),
        ((-1.0, 1.0), 0.0),
        ((-1.0, 1.0), 30.0),
        ((1.0, -1.0), 75.0),
    ] {
        shown.set(GraphicsLayer {
            scale_x: scale.0,
            scale_y: scale.1,
            rotation_z: turn,
            shape: LayerShape::Rounded(corners),
            clip: true,
            ..GraphicsLayer::default()
        });
        shell.update();
        shell.update();
        let frame = shell.renderer().capture_frame(WIDTH, HEIGHT);
        let pixels = frame.expect("the photo draws a frame").pixels;
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (index % WIDTH as usize, index / WIDTH as usize);
            let ink = 255.0 * share(x, y, scale, turn);
            let drawn = 255.0 - f32::from(pixel[0]);
            assert!(
                (drawn - ink).abs() <= TOLERANCE,
                "scaled by {scale:?} and turned by {turn}: the pixel at ({x}, {y}) has \
                 {drawn} of 255 parts of ink and not {ink}"
            );
        }
    }
}
