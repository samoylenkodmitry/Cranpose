// A layer that turns or mirrors cuts its content by its own round corners,
// each with its own radius, and every edge blends over one pixel.

use std::{cell::Cell, f32::consts::PI, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::{CompileHoldGuard, WgpuRenderer};
use cranpose_ui::{Box, BoxSpec, Color, Modifier};
use cranpose_ui_graphics::{CompositingStrategy, GraphicsLayer, LayerShape, RoundedCornerShape};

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

fn round_corners() -> LayerShape {
    let [top_left, top_right, bottom_right, bottom_left] = RADII;
    let corners = RoundedCornerShape::new(top_left, top_right, bottom_right, bottom_left);
    LayerShape::Rounded(corners)
}

// A layer that draws through a surface of its own.
fn surface_layer() -> GraphicsLayer {
    GraphicsLayer {
        compositing_strategy: CompositingStrategy::Offscreen,
        ..GraphicsLayer::default()
    }
}

// The page with the photo, a surface that lasts from frame to frame, and the
// state that places the photo.
fn photo_page(renderer: WgpuRenderer) -> (AppShell<WgpuRenderer>, MutableState<GraphicsLayer>) {
    let installed: Rc<Cell<Option<MutableState<GraphicsLayer>>>> = Rc::default();
    let install = Rc::clone(&installed);
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let shown = rememberMutableStateOf(GraphicsLayer::default);
            install.set(Some(shown));
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(surface_layer)
                    .background(Color::WHITE),
                BoxSpec::default(),
                move || Photo(shown),
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    let shown = installed.get().expect("the photo was composed");
    (shell, shown)
}

// The ink of each pixel of the next frame, of 255.
fn ink(shell: &mut AppShell<WgpuRenderer>) -> Vec<f32> {
    shell.update();
    let frame = shell.renderer().capture_frame(WIDTH, HEIGHT);
    let pixels = frame.expect("the photo draws a frame").pixels;
    let pixels = pixels.as_chunks::<4>().0;
    pixels
        .iter()
        .map(|pixel| 255.0 - f32::from(pixel[0]))
        .collect()
}

// The pixel whose ink lies off the photo's share by more than TOLERANCE.
fn off_share(ink: &[f32], scale: (f32, f32), turn: f32) -> Option<String> {
    ink.iter().enumerate().find_map(|(index, &drawn)| {
        let (x, y) = (index % WIDTH as usize, index / WIDTH as usize);
        let wanted = 255.0 * share(x, y, scale, turn);
        ((drawn - wanted).abs() > TOLERANCE)
            .then(|| format!("the pixel at ({x}, {y}) has {drawn} parts of ink and not {wanted}"))
    })
}

#[test]
fn a_turned_layer_cuts_its_content_by_its_own_corners() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let (mut shell, shown) = photo_page(renderer);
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
            shape: round_corners(),
            clip: true,
            ..GraphicsLayer::default()
        });
        shell.update();
        let off = off_share(&ink(&mut shell), scale, turn);
        assert_eq!(off, None, "scaled by {scale:?} and turned by {turn}");
    }
}

// A blend that loses its outer half on the straight edges shows less ink than
// the layer has area. The camera stands so far off that the turned layer only
// gets lower.
#[test]
fn a_reduced_layer_keeps_the_outer_half_of_its_edges() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let (mut shell, shown) = photo_page(renderer);
    let cut_off: f32 = RADII
        .iter()
        .map(|radius| (1.0 - 0.25 * PI) * radius * radius)
        .sum();
    let area = PHOTO.0 * PHOTO.1 - cut_off;
    for (scale, lean, turn) in [
        (0.3, 0.0, 30.0),
        (0.55, 0.0, 30.0),
        (1.0, 75.0, 0.0),
        (1.0, 80.0, 30.0),
        (1.0, 89.7, 0.0),
    ] {
        shown.set(GraphicsLayer {
            scale,
            rotation_x: lean,
            rotation_z: turn,
            camera_distance: 1e5,
            shape: round_corners(),
            clip: true,
            ..GraphicsLayer::default()
        });
        shell.update();
        let drawn = ink(&mut shell).iter().sum::<f32>() / 255.0;
        let wanted = area * scale * scale * (lean * PI / 180.0).cos();
        assert!(
            (drawn - wanted).abs() <= 0.01 * wanted,
            "scaled by {scale}, leant by {lean} and turned by {turn}: {drawn} pixels of ink and \
             not {wanted}"
        );
    }
}

#[test]
fn a_card_that_starts_to_turn_shows_while_its_pipeline_compiles() {
    let parts = support::headless_renderer_parts_compiling_in_background();
    let (_lock, renderer) = parts.expect("headless renderer");
    let (mut shell, shown) = photo_page(renderer);
    let turned = |clip: bool| GraphicsLayer {
        rotation_z: 30.0,
        shape: round_corners(),
        clip,
        ..surface_layer()
    };
    let settled = |shell: &mut AppShell<WgpuRenderer>| {
        support::settle(|| {
            let ink = ink(shell);
            let stats = shell.renderer().last_frame_stats();
            (stats.expect("frame statistics"), ink)
        })
    };
    // An earlier screen leaves the pipeline of a layer without a round clip.
    shown.set(turned(false));
    let square = settled(&mut shell);
    support::wait_for_background_compiler_idle();

    let hold = CompileHoldGuard::install();
    shown.set(turned(true));
    let first = ink(&mut shell);
    let farthest = |one: &[f32], other: &[f32]| {
        one.iter()
            .zip(other)
            .map(|(one, other)| (one - other).abs())
            .fold(0.0, f32::max)
    };
    assert!(
        farthest(&first, &square) <= TOLERANCE,
        "the card shows with square corners"
    );
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("frame statistics");
    assert!(
        stats.placeholder_draws > 0,
        "the frame waits for a pipeline: {stats:?}"
    );

    drop(hold);
    assert_eq!(off_share(&settled(&mut shell), (1.0, 1.0), 30.0), None);
}
