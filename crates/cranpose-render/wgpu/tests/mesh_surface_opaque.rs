//! Surfaces that an app's shader colours: what shows through each of them, and
//! what the nearest one hides.

use std::{
    cell::{Cell, RefCell},
    sync::{Arc, OnceLock},
};

use cranpose_core::{MutableState, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_wgpu::CapturedFrame;
use cranpose_ui::{
    Color, GraphicsLayer, Modifier, Size,
    space::{
        Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Shaded,
        TextureEdges, Vec3,
    },
    widgets::{Box, BoxSpec},
};

use crate::support;

const WIDTH: u16 = 400;
const HEIGHT: u16 = 300;
// The row of pixels through the middle of each panel, and one beside them.
const PANELS: u16 = HEIGHT / 2;
const BESIDE: u16 = 250;
const FOCAL_LENGTH: f32 = 600.0;
const EYE_Z: f32 = -600.0;
// The panels stand side by side on `z = 0`, where a unit is a pixel.
const PANEL: f32 = 50.0;
const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];

const KEEPS: &str = r"
fn shade(surface: ShadedSurface) -> vec4<f32> {
    return vec4<f32>(shaded_param(0u), shaded_param(1u), shaded_param(2u), 1.0) * surface.color.a;
}
";
const FADES: &str = r"
fn shade(surface: ShadedSurface) -> vec4<f32> {
    return vec4<f32>(shaded_param(0u), shaded_param(1u), shaded_param(2u), 1.0) * 0.5;
}
";
const CUTS: &str = r"
fn shade(surface: ShadedSurface) -> vec4<f32> {
    if (surface.uv.x > 0.5) {
        discard;
    }
    return vec4<f32>(shaded_param(0u), shaded_param(1u), shaded_param(2u), 1.0);
}
";

thread_local! {
    static SAMPLES: Cell<Multisample> = const { Cell::new(Multisample::Off) };
    static LIGHT: Cell<bool> = const { Cell::new(false) };
    // The alpha of the panel that the test fades.
    static ALPHA: RefCell<Option<MutableState<f32>>> = const { RefCell::new(None) };
}

fn shaded(shader: &'static str, color: [f32; 3]) -> Shaded {
    static SHADERS: [OnceLock<Arc<str>>; 3] = [const { OnceLock::new() }; 3];
    let place = [KEEPS, FADES, CUTS].iter().position(|&own| own == shader);
    let source = &SHADERS[place.expect("one of the shaders")];
    let mut params = [0.0; Shaded::PARAMS];
    params[..3].copy_from_slice(&color);
    Shaded::new(Arc::clone(source.get_or_init(|| Arc::from(shader))), params)
}

#[composable(no_skip)]
fn Panel(
    (mesh, material): (Arc<Mesh>, Material),
    (at, side): (Vec3, (f32, f32)),
    (content, alpha): (Option<Color>, impl Fn() -> f32 + 'static),
) {
    let place = Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(side.0, side.1, 1.0)))
        .then(&Mat4::translation(at));
    let size = Size {
        width: 64.0,
        height: 64.0,
    };
    let surface = Modifier::empty()
        .required_size(size)
        .graphics_layer(move || GraphicsLayer {
            alpha: alpha(),
            ..GraphicsLayer::DEFAULT
        })
        .mesh_surface(move || MeshSurface {
            mesh: Arc::clone(&mesh),
            transform: place,
            material: material.clone(),
            casts_shadow: false,
            solid: false,
        });
    let surface = match content {
        Some(color) => surface.background(color),
        None => surface,
    };
    Box(surface, BoxSpec::default(), || {});
}

// The column of pixels through the middle of a panel.
fn panel_column(place: u16) -> u16 {
    place * 62 + 45
}

fn panel_at(place: u16) -> Vec3 {
    let x = f32::from(panel_column(place)) - f32::from(WIDTH / 2);
    Vec3::new(x, 0.0, 0.0)
}

// Red panels before a green wall. The first one lies nearer than another red
// one that the wall hides.
#[composable]
fn PanelScene() {
    let sheet = remember(|| Arc::new(Mesh::plane().with_texture_edges(TextureEdges::Seams)));
    let sheet = sheet.with(Arc::clone);
    let fading = rememberMutableStateOf(|| 1.0);
    ALPHA.with(|slot| *slot.borrow_mut() = Some(fading));
    let size = Size::new(f32::from(WIDTH), f32::from(HEIGHT));
    let page = Modifier::empty().size(size).background(Color::BLACK);
    let scene = page.scene3d(|| Scene3d {
        camera: Camera::look_at(
            Vec3::new(0.0, 0.0, EYE_Z),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
            FOCAL_LENGTH,
        ),
        light: LIGHT.with(Cell::get).then_some(Light {
            direction: Vec3::new(0.0, 0.0, 1.0),
            ambient: 0.2,
            shadows: true,
            size: 0.0,
        }),
        eye: None,
        multisample: SAMPLES.with(Cell::get),
    });
    Box(scene, BoxSpec::default(), move || {
        let side = (PANEL, PANEL);
        let red = |shader| (Arc::clone(&sheet), Material::Shaded(shaded(shader, RED)));
        let clear = Color(1.0, 1.0, 1.0, 0.5);
        Panel(red(KEEPS), (panel_at(0), side), (None, || 1.0));
        Panel(red(KEEPS), (panel_at(1), side), (Some(clear), || 1.0));
        Panel(
            red(KEEPS),
            (panel_at(2), side),
            (None, move || fading.get()),
        );
        Panel(red(FADES), (panel_at(3), side), (None, || 1.0));
        Panel(red(CUTS), (panel_at(4), side), (None, || 1.0));
        let stated = Material::Shaded(shaded(FADES, RED).opaque());
        Panel(
            (Arc::clone(&sheet), stated),
            (panel_at(5), side),
            (None, || 1.0),
        );
        let wall = (Arc::clone(&sheet), Material::Shaded(shaded(KEEPS, GREEN)));
        Panel(
            wall,
            (Vec3::new(0.0, 0.0, 300.0), (2000.0, 1500.0)),
            (Some(Color::WHITE), || 1.0),
        );
        Panel(
            red(KEEPS),
            (Vec3::new(0.0, 0.0, 600.0), (4000.0, 3000.0)),
            (None, || 1.0),
        );
    });
}

fn color_at(frame: &CapturedFrame, (column, row): (u16, u16)) -> [u8; 2] {
    let index = (usize::from(row) * usize::from(WIDTH) + usize::from(column)) * 4;
    [frame.pixels[index], frame.pixels[index + 1]]
}

fn assert_color(frame: &CapturedFrame, at: (u16, u16), expected: [u8; 2], what: &str) {
    let color = color_at(frame, at);
    let near = |channel: usize| color[channel].abs_diff(expected[channel]) <= 2;
    assert!(near(0) && near(1), "{what}: {color:?}, not {expected:?}");
}

#[test]
fn a_shaded_surface_shows_what_lies_behind_it_where_it_is_not_opaque() {
    let modes =
        [Multisample::Off, Multisample::X4].map(|samples| [(samples, false), (samples, true)]);
    for (samples, light) in modes.into_iter().flatten() {
        SAMPLES.with(|cell| cell.set(samples));
        LIGHT.with(|cell| cell.set(light));
        let (width, height) = (u32::from(WIDTH), u32::from(HEIGHT));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let Some((_lock, mut shell)) =
            support::app_shell_for(PanelScene, width, height, format, |_| {})
        else {
            return;
        };
        let (frame, _) = support::warm_shell_frame(&mut shell, width, height);
        let middle = |place| (panel_column(place), PANELS);
        assert_color(
            &frame,
            (WIDTH / 2, BESIDE),
            [0, 255],
            "the wall hides the farther one",
        );
        assert_color(
            &frame,
            middle(0),
            [255, 0],
            "an opaque panel hides the wall",
        );
        assert_color(
            &frame,
            middle(1),
            [128, 127],
            "clear content shows the wall",
        );
        assert_color(&frame, middle(2), [255, 0], "a layer that is not faded yet");
        assert_color(
            &frame,
            middle(3),
            [128, 127],
            "a shader that fades shows the wall",
        );
        let cut = middle(4).0;
        assert_color(
            &frame,
            (cut - 12, PANELS),
            [255, 0],
            "the half that is not cut",
        );
        assert_color(
            &frame,
            (cut + 12, PANELS),
            [0, 255],
            "the wall shows in the cut half",
        );

        assert_color(
            &frame,
            middle(5),
            [128, 0],
            "a surface stated to be opaque does not blend",
        );

        let alpha = ALPHA.with(|slot| slot.borrow().expect("the scene composed"));
        for (value, expected) in [(0.5, [128, 127]), (1.0, [255, 0])] {
            alpha.set(value);
            let (_, frame) = support::update_and_capture(&mut shell, width, height);
            assert_color(&frame, middle(2), expected, "a layer that fades");
        }
    }
}
