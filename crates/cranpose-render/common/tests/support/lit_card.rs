// The light of elevation shadows hangs over the middle of the window's top
// edge, as Android's RenderNode and Skia have it, so a card casts its shadow
// away from there. A layer that is mirrored or turned moves the card and not
// the light. Each renderer runs this check through its own frames.

use std::{cell::Cell, f32::consts::PI, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::Renderer;
use cranpose_ui::{Box, BoxSpec, Color, Modifier};
use cranpose_ui_graphics::GraphicsLayer;

use super::mirrored_card::furthest_apart;

pub(crate) const WIDTH: u32 = 900;
pub(crate) const HEIGHT: u32 = 700;

const CARD_WIDTH: f32 = 160.0;
const CARD_HEIGHT: f32 = 100.0;
// How far a channel may lie off where a surface is sampled.
const TOLERANCE: u8 = 3;

// A card in a layer that fills the window.
#[derive(Clone, Copy, PartialEq)]
struct Scene {
    // The scales of the layer on x and on y.
    scale: (f32, f32),
    // The turn of the layer, in degrees.
    turn: f32,
    // The middle of the card, from the middle of the layer.
    card: (f32, f32),
}

fn compose_scene(scene: MutableState<Scene>) {
    let layer = Modifier::empty()
        .fill_max_size()
        .graphics_layer(move || GraphicsLayer {
            scale_x: scene.value().scale.0,
            scale_y: scene.value().scale.1,
            rotation_z: scene.value().turn,
            ..Default::default()
        });
    Box(layer, BoxSpec::default(), move || {
        let (x, y) = scene.value().card;
        Box(
            Modifier::empty()
                .offset(
                    0.5 * (WIDTH as f32 - CARD_WIDTH) + x,
                    0.5 * (HEIGHT as f32 - CARD_HEIGHT) + y,
                )
                .size_points(CARD_WIDTH, CARD_HEIGHT)
                .rounded_corners(12.0)
                .shadow(24.0)
                .background(Color::from_rgb_u8(240, 200, 90)),
            BoxSpec::default(),
            || {},
        );
    });
}

pub(crate) fn mirrored_card_casts_its_shadow_away_from_the_light<R: Renderer>(
    renderer: R,
    picture: impl Fn(&mut AppShell<R>) -> Vec<u8>,
) where
    R::Error: std::fmt::Debug,
{
    let plain = Scene {
        scale: (1.0, 1.0),
        turn: 0.0,
        card: (-260.0, 130.0),
    };
    let installed: Rc<Cell<Option<MutableState<Scene>>>> = Rc::default();
    let install = Rc::clone(&installed);
    let mut shell = AppShell::new_with_size(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let scene = rememberMutableStateOf(|| plain);
            install.set(Some(scene));
            Box(
                Modifier::empty().fill_max_size().background(Color::WHITE),
                BoxSpec::default(),
                move || compose_scene(scene),
            );
        },
        (WIDTH, HEIGHT),
        (WIDTH as f32, HEIGHT as f32),
    );
    shell.update();
    let scene = installed.get().expect("the card was composed");
    let mut drawn = |shown: Scene| {
        scene.set(shown);
        shell.update();
        shell.update();
        picture(&mut shell)
    };

    let first = drawn(plain);
    let red_at = |x: f32, y: f32| {
        let (x, y) = (0.5 * WIDTH as f32 + x, 0.5 * HEIGHT as f32 + y);
        first[(y as usize * WIDTH as usize + x as usize) * 4]
    };
    let ((x, y), beside) = (plain.card, 0.5 * CARD_WIDTH + 12.0);
    let (left, right) = (red_at(x - beside, y), red_at(x + beside, y));
    assert!(
        left + 5 < right,
        "a card left of the light casts its shadow to the left: {left} beside {right}"
    );

    for (scale, turn) in [
        ((-1.0, 1.0), 0.0),
        ((1.0, -1.0), 0.0),
        ((-1.0, -1.0), 0.0),
        ((1.0, 1.0), 180.0),
    ] {
        let (sin, cos) = (turn * PI / 180.0).sin_cos();
        let (scaled_x, scaled_y) = (scale.0 * x, scale.1 * y);
        let lands = (
            (scaled_x * cos - scaled_y * sin).round(),
            (scaled_x * sin + scaled_y * cos).round(),
        );
        let turned = drawn(Scene {
            scale,
            turn,
            ..plain
        });
        let there = drawn(Scene {
            card: lands,
            ..plain
        });
        let (apart, at_x, at_y) = furthest_apart(&turned, &there, WIDTH);
        assert!(
            apart <= TOLERANCE,
            "the card of a layer scaled by {scale:?} and turned by {turn} is {apart} off a plain \
             card in its place at ({at_x}, {at_y})"
        );
    }
}
