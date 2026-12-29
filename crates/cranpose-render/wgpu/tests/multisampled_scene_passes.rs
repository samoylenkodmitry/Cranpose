//! The passes of a page that holds 3D scenes of several samples in a pixel.

use std::{cell::Cell, sync::Arc};

use cranpose_core::remember;
use cranpose_macros::composable;
use cranpose_ui::{
    Color, Modifier, Size,
    space::{Camera, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
    widgets::{Box, BoxSpec},
};

use crate::support;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 160;
const SIDE: f32 = 120.0;
const LEFTS: [f32; 2] = [20.0, 180.0];
const GREY: Color = Color(0.5, 0.5, 0.5, 1.0);
const RED: Color = Color(1.0, 0.0, 0.0, 1.0);
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);

thread_local! {
    static SCENES: Cell<usize> = const { Cell::new(1) };
}

#[composable]
fn Ball(left: f32) {
    let sphere = remember(|| Arc::new(Mesh::sphere(48, 24))).with(Arc::clone);
    let scene = Modifier::empty()
        .offset(left, 20.0)
        .size(Size::new(SIDE, SIDE))
        .scene3d(|| Scene3d {
            camera: Camera::look_at(
                Vec3::new(0.0, 0.0, -600.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                600.0,
            ),
            light: None,
            eye: None,
            multisample: Multisample::X4,
        });
    Box(scene, BoxSpec::default(), move || {
        let mesh = Arc::clone(&sphere);
        let side = Size::new(64.0, 64.0);
        let ball = Modifier::empty()
            .required_size(side)
            .mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&mesh),
                transform: Mat4::scaling(Vec3::new(40.0, 40.0, 40.0)),
                material: Material::Emissive,
                casts_shadow: false,
                solid: false,
            })
            .background(RED);
        Box(ball, BoxSpec::default(), || {});
    });
}

// Scenes, each over a grey ground and under a blue stripe.
#[composable]
fn Page() {
    let page = Modifier::empty()
        .size(Size::new(WIDTH as f32, HEIGHT as f32))
        .background(Color::WHITE);
    Box(page, BoxSpec::default(), || {
        for left in LEFTS.into_iter().take(SCENES.with(Cell::get)) {
            let ground = Modifier::empty().offset(left, 20.0);
            let ground = ground.size(Size::new(SIDE, SIDE)).background(GREY);
            Box(ground, BoxSpec::default(), || {});
            Ball(left);
            let stripe = Modifier::empty().offset(left, 90.0);
            let stripe = stripe.size(Size::new(SIDE, 10.0)).background(BLUE);
            Box(stripe, BoxSpec::default(), || {});
        }
    });
}

#[test]
fn a_scene_of_several_samples_adds_no_pass_to_the_page() {
    let mut passes = Vec::new();
    for scenes in 1..=LEFTS.len() {
        SCENES.with(|cell| cell.set(scenes));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let Some((_lock, mut shell)) = support::app_shell_for(Page, WIDTH, HEIGHT, format, |_| {})
        else {
            return;
        };
        let (frame, stats) = support::warm_shell_frame(&mut shell, WIDTH, HEIGHT);
        let pixel = |x: f32, y: f32| {
            let index = (y as usize * frame.width as usize + x as usize) * 4;
            <[u8; 3]>::try_from(&frame.pixels[index..index + 3]).expect("three channels")
        };
        for left in LEFTS.into_iter().take(scenes) {
            let middle = left + SIDE / 2.0;
            assert_eq!(pixel(middle, 80.0), [255, 0, 0], "the ball over its ground");
            assert_eq!(pixel(middle, 95.0), [0, 0, 255], "the stripe over the ball");
            assert_eq!(pixel(left + 5.0, 25.0), [128; 3], "the ground by the ball");
        }
        assert_eq!(pixel(160.0, 80.0), [255; 3], "the page between the scenes");
        passes.push(stats.pass_count);
    }
    assert_eq!(
        passes[1],
        passes[0] + 1,
        "a second scene brings its own pass"
    );
}
