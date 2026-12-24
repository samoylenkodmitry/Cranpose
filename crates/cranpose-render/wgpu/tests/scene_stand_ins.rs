//! What a scene shows while the pipelines of its surfaces compile.

use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, remember, rememberMutableStateOf};
use cranpose_render_wgpu::{CapturedFrame, CompileHoldGuard, WgpuRenderer};
use cranpose_ui::{
    Color, Modifier,
    space::{Camera, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{GraphicsLayer, LayerShape, RoundedCornerShape};

use crate::support;

const SIZE: u32 = 96;
const SCREEN: f32 = 64.0;
const INSET: f32 = 16.0;
const KEY: f32 = 32.0;
const PAGE: Color = Color(0.0, 0.0, 1.0, 1.0);
const WALL: Color = Color(1.0, 1.0, 1.0, 1.0);
const BUTTON: Color = Color(1.0, 0.0, 0.0, 1.0);
const LAUNCH: Duration = Duration::from_secs(30);

// A screen with a button in its middle, turned by `turn`, one focal length
// from the eye: it shows at its own size.
#[expect(non_snake_case, reason = "a composable function")]
fn Screen(multisample: Multisample, turn: f32) {
    let plane = remember(|| Arc::new(Mesh::plane())).with(Arc::clone);
    let scene = Modifier::empty()
        .size_points(SIZE as f32, SIZE as f32)
        .scene3d(move || Scene3d {
            camera: Camera::look_at(
                Vec3::new(0.0, 0.0, -300.0),
                Vec3::ZERO,
                Vec3::new(0.0, 1.0, 0.0),
                300.0,
            ),
            light: None,
            eye: None,
            multisample,
        });
    Box(scene, BoxSpec::default(), move || {
        let plane = Arc::clone(&plane);
        Box(
            Modifier::empty()
                .size_points(SCREEN, SCREEN)
                .mesh_surface(move || MeshSurface {
                    mesh: Arc::clone(&plane),
                    transform: Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
                        .then(&Mat4::scaling(Vec3::new(SCREEN, SCREEN, 1.0)))
                        .then(&Mat4::rotation_y(turn)),
                    material: Material::Unlit,
                    casts_shadow: false,
                    solid: true,
                })
                .background(WALL),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty()
                        .padding(INSET)
                        .size_points(KEY, KEY)
                        .background(BUTTON),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
}

struct Page {
    shell: AppShell<WgpuRenderer>,
    open: MutableState<bool>,
}

impl Page {
    // A page that draws a layer with the pipelines of every page, then holds
    // a scene once `open`.
    fn new(renderer: WgpuRenderer, multisample: Multisample, turn: f32) -> Self {
        let open: Rc<Cell<Option<MutableState<bool>>>> = Rc::default();
        let held = Rc::clone(&open);
        let mut shell = AppShell::new(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let open = rememberMutableStateOf(|| false);
                held.set(Some(open));
                Box(
                    Modifier::empty()
                        .size_points(SIZE as f32, SIZE as f32)
                        .background(PAGE),
                    BoxSpec::default(),
                    move || {
                        Box(
                            Modifier::empty()
                                .size_points(8.0, 8.0)
                                .graphics_layer(|| GraphicsLayer {
                                    alpha: 0.5,
                                    clip: true,
                                    shape: LayerShape::Rounded(RoundedCornerShape::uniform(2.0)),
                                    ..GraphicsLayer::default()
                                })
                                .background(BUTTON),
                            BoxSpec::default(),
                            || {},
                        );
                        if open.get() {
                            Screen(multisample, turn);
                        }
                    },
                );
            },
        );
        shell.set_viewport(SIZE as f32, SIZE as f32);
        shell.set_buffer_size(SIZE, SIZE);
        let open = open.get().expect("the page composed");
        Self { shell, open }
    }

    fn frame(&mut self) -> CapturedFrame {
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(SIZE, SIZE)
            .expect("a frame")
    }

    // The frame that lacks nothing.
    fn settled(&mut self) -> CapturedFrame {
        let deadline = Instant::now() + LAUNCH;
        loop {
            let frame = self.frame();
            if !self.shell.renderer().needs_frame_warmup() {
                return frame;
            }
            assert!(Instant::now() < deadline, "the page never settled");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

// The first frame of the open page, whose scene has no pipeline yet, and the
// last one.
fn first_and_last(multisample: Multisample, turn: f32) -> (CapturedFrame, CapturedFrame) {
    let (_lock, renderer) =
        support::headless_renderer_parts_compiling_in_background().expect("GPU required");
    let mut page = Page::new(renderer, multisample, turn);
    page.settled();
    support::wait_for_background_compiler_idle();
    let hold = CompileHoldGuard::install();
    page.open.set(true);
    let first = page.frame();
    drop(hold);
    (first, page.settled())
}

#[test]
fn a_screen_that_faces_the_eye_shows_in_the_scenes_first_frame() {
    for multisample in [Multisample::Off, Multisample::X4] {
        let (first, last) = first_and_last(multisample, 0.0);
        support::assert_bytes_within(
            "the screen before and after its pipeline lands",
            SIZE,
            &first.pixels,
            &last.pixels,
            1,
        );
    }
}

#[test]
fn a_turned_screen_waits_for_its_pipeline() {
    let (first, last) = first_and_last(Multisample::Off, 0.6);
    let middle = (SIZE as usize / 2 * SIZE as usize + SIZE as usize / 2) * 4;
    assert_eq!(first.pixels[middle..middle + 4], [0, 0, 255, 255]);
    assert_eq!(last.pixels[middle..middle + 4], [255, 0, 0, 255]);
}
