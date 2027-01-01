// A page of the framework's effects. It writes no shader and asks for no
// device, so on WebGL each effect draws from the GLSL that the build wrote:
// `just web-effects-check` fails for a shader without it.
#![cfg(target_arch = "wasm32")]

use std::sync::Arc;

use cranpose::{
    AppLauncher,
    liquid::prelude::*,
    prelude::*,
    space::{self, Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
};
use cranpose_ui::text::TextUnit;
use cranpose_ui_graphics::{
    Brush, CutDirection, DrawStyle, GradientBlurDirection, GradientBlurProfile,
    GradientCutMaskSpec, GradientFadeMaskSpec, GraphicsLayer, Path, Point, RenderEffect,
    gradient_cut_mask_effect, gradient_fade_dst_out_effect, rounded_alpha_mask_effect,
};
use wasm_bindgen::prelude::*;

#[global_allocator]
static HEAP: cranpose::web::Heap = cranpose::web::Heap::new();

const FONT: &[u8] = include_bytes!("../../../../cranpose-ui/assets/CranposeTestMono.ttf");
const TILE: Size = Size::new(60.0, 40.0);

const BARS_AT_STEP: i32 = 4;
const LAST_LOADING_STEP: i32 = 8;

#[composable]
fn Tile(modifier: Modifier) {
    let modifier = Modifier::empty().padding(5.0).then(modifier);
    let tile = modifier.size(TILE).background(Color(0.85, 0.2, 0.3, 1.0));
    Box(tile, BoxSpec::default(), || {});
}

fn with_effect(effect: fn(f32, f32) -> RenderEffect) -> Modifier {
    Modifier::empty().graphics_layer(move || GraphicsLayer {
        render_effect: Some(effect(TILE.width, TILE.height)),
        ..GraphicsLayer::default()
    })
}

#[composable]
fn Effects() {
    Row(Modifier::empty().height(60.0), RowSpec::default(), || {
        Tile(with_effect(|width, height| {
            gradient_cut_mask_effect(&GradientCutMaskSpec::default(), width, height)
        }));
        Tile(with_effect(|width, height| {
            rounded_alpha_mask_effect(width, height, 18.0, 6.0)
        }));
        Tile(with_effect(|width, height| {
            let fade = GradientFadeMaskSpec {
                start: 0.0,
                end: height,
                direction: CutDirection::TopToBottom,
            };
            gradient_fade_dst_out_effect(&fade, width, height)
        }));
        Tile(with_effect(|_, _| RenderEffect::blur(4.0)));
        Tile(with_effect(|_, _| RenderEffect::offset(3.0, 3.0)));
    });
}

#[composable]
fn Layers() {
    Row(Modifier::empty().height(60.0), RowSpec::default(), || {
        Tile(Modifier::empty().graphics_layer(|| GraphicsLayer {
            rotation_y: 30.0,
            alpha: 0.5,
            ..GraphicsLayer::default()
        }));
        Tile(Modifier::empty().shadow(8.0));
        Box(
            Modifier::empty()
                .size(Size::new(120.0, 60.0))
                .scene3d(|| Scene3d {
                    camera: Camera::look_at(
                        Vec3::new(60.0, 30.0, -200.0),
                        Vec3::new(60.0, 30.0, 0.0),
                        Vec3::new(0.0, 1.0, 0.0),
                        200.0,
                    ),
                    light: Some(Light {
                        direction: Vec3::new(0.4, 0.5, 1.0),
                        ambient: 0.3,
                        shadows: true,
                        size: 0.0,
                    }),
                    eye: None,
                    multisample: Multisample::X4,
                }),
            BoxSpec::default(),
            || {
                let ball = Arc::new(Mesh::sphere(24, 12));
                Tile(Modifier::empty().mesh_surface(move || {
                    let place = Mat4::translation(Vec3::new(60.0, 30.0, 0.0));
                    MeshSurface {
                        mesh: Arc::clone(&ball),
                        transform: Mat4::scaling(Vec3::new(20.0, 20.0, 20.0)).then(&place),
                        material: Material::Lit,
                        casts_shadow: true,
                        solid: true,
                    }
                }));
            },
        );
    });
}

#[composable]
fn Glazed() {
    let row = Modifier::empty().fill_max_width().height(140.0);
    let stripes = row.draw_behind(|scope| {
        let colors = vec![Color::RED, Color::GREEN, Color::BLUE];
        scope.draw_rect(Brush::linear_gradient(colors));
    });
    Box(stripes, BoxSpec::default(), || {
        let glass = Modifier::empty().padding(20.0).size(Size::new(180.0, 90.0));
        GlassSurface(glass, Glass::regular(), || {
            Text("On glass", Modifier::empty(), TextStyle::default());
        });
        let blurred = Modifier::empty().size(Size::new(320.0, 20.0));
        let blurred = blurred.backdrop_gradient_blur(
            Dp(12.0),
            Dp(0.0),
            GradientBlurDirection::default(),
            GradientBlurProfile::default(),
        );
        Box(blurred, BoxSpec::default(), || {});
    });
}

#[composable]
fn BrushedText() {
    let brush = Brush::linear_gradient(vec![Color::RED, Color::BLUE]);
    let style = TextStyle::from_span_style(SpanStyle {
        brush: Some(brush),
        font_size: TextUnit::Sp(30.0),
        ..SpanStyle::default()
    });
    Text("Gradient", Modifier::empty().height(60.0), style);
}

fn control_row() -> Modifier {
    Modifier::empty().fill_max_width().height(80.0)
}

#[composable]
fn Switches() {
    Box(control_row(), BoxSpec::default(), || {
        LiquidToggle(Modifier::empty(), true, |_| {});
    });
    Box(control_row(), BoxSpec::default(), || {
        let width = Modifier::empty().width(300.0);
        LiquidSegmentedControl(
            width,
            1,
            |_| {},
            |scope| {
                for label in ["One", "Two", "Three"] {
                    scope.segment(label);
                }
            },
        );
    });
}

#[composable]
fn Bars() {
    Box(control_row(), BoxSpec::default(), || {
        LiquidTabBar(
            Modifier::empty(),
            LiquidTabBarSpec::default(),
            0,
            |_| {},
            |scope| {
                scope.tab(icons::SEARCH, "Search");
                scope.tab(icons::SHARE, "Share");
            },
        );
    });
    Box(control_row(), BoxSpec::default(), || {
        GlassButton(
            Modifier::empty(),
            GlassButtonSpec::default(),
            || {},
            || {
                GlassButtonLabel("Press".into(), GlassButtonSpec::default());
            },
        );
    });
}

#[composable]
fn AllEffects() {
    LiquidTheme(LiquidThemeSpec::default(), || {
        Column(
            Modifier::empty().fill_max_width(),
            ColumnSpec::default(),
            || {
                Glazed();
                Effects();
                Layers();
                BrushedText();
                Switches();
                Bars();
            },
        );
    });
}

// A screen that loads from `first` on: the bars come some frames after the
// switches, and a row under them is gone before its programs are built.
#[composable]
fn LoadingScreen(first: i32) {
    let step = rememberMutableStateOf(move || first);
    LaunchedEffect((), async move |scope| {
        for next in first + 1..=LAST_LOADING_STEP {
            scope.with_frame_nanos(|_| {}).await;
            step.set(next);
        }
    });
    Glazed();
    Switches();
    if step.get() >= BARS_AT_STEP {
        Bars();
    }
    if step.get() < LAST_LOADING_STEP {
        Effects();
    }
}

// A glass alone. A click on it folds its edge and opens another screen under it.
// That one stands there whole from the first frame on when `opened`.
#[composable]
fn GlassFirst(opened: bool) {
    let clicked = rememberMutableStateOf(|| opened);
    LiquidTheme(LiquidThemeSpec::default(), move || {
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            let mut glass = Glass::regular();
            if clicked.get() {
                glass = glass.fold_depth(12.0);
            }
            let place = Modifier::empty().size(Size::new(180.0, 90.0));
            let place = place.clickable(move |_| clicked.set(true));
            GlassSurface(place, glass, || {});
            if clicked.get() {
                LoadingScreen(if opened { LAST_LOADING_STEP } else { 0 });
            }
        });
    });
}

// An area of 24 slices under a curve that starts `inset` from the left. Its
// sides stand between the edges of the pixels.
fn area(inset: f32) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(inset, 90.0));
    for step in 0..=24u8 {
        let along = f32::from(step);
        let height = 45.0 + 35.0 * (along * 0.7 + inset).sin();
        path.line_to(Point::new(inset + along * 6.3, 90.0 - height));
    }
    path.line_to(Point::new(inset + 24.0 * 6.3, 90.0));
    path.close();
    path
}

#[composable]
fn PathCanvas(modifier: Modifier) {
    let place = modifier.size(Size::new(200.0, 90.0));
    Canvas(place, |scope| {
        let ink = Color(0.1, 0.3, 0.8, 0.6);
        let ramp = |colors| Brush::vertical_gradient(colors, 0.0, 90.0);
        let two = vec![Color::RED.with_alpha(0.8), Color::GREEN.with_alpha(0.2)];
        let three = vec![Color::BLUE, Color::GREEN.with_alpha(0.5), Color::RED];
        for (inset, brush) in [
            (3.4, Brush::solid(ink)),
            (12.7, ramp(two)),
            (23.2, ramp(three)),
            (41.6, Brush::solid(ink)),
        ] {
            scope.draw_path(&area(inset), brush, DrawStyle::Fill);
        }
    });
}

// Path fills one over the other: alone, under a rounded clip and turned. A click
// moves them all down, the next one back.
#[composable]
fn Paths() {
    let down = rememberMutableStateOf(|| false);
    let page = Modifier::empty().graphics_layer(move || GraphicsLayer {
        translation_y: if down.get() { 9.0 } else { 0.0 },
        ..GraphicsLayer::default()
    });
    let page = page.clickable(move |_| down.set(!down.get()));
    Column(page, ColumnSpec::default(), || {
        PathCanvas(Modifier::empty());
        PathCanvas(Modifier::empty().rounded_corners(30.0).clip_to_bounds());
        PathCanvas(Modifier::empty().graphics_layer(|| GraphicsLayer {
            rotation_z: 7.0,
            ..GraphicsLayer::default()
        }));
    });
}

// A square of `size` that stands `turn` radians about the upright axis at `center`.
#[composable]
fn Pane(color: Color, material: Material, (size, turn, center): (f32, f32, Vec3)) {
    let mesh = Arc::new(Mesh::plane());
    let place = Mat4::translation(Vec3::new(-0.5, -0.5, 0.0))
        .then(&Mat4::scaling(Vec3::new(size, size, 1.0)))
        .then(&Mat4::rotation_y(turn))
        .then(&Mat4::translation(center));
    let pane = Modifier::empty()
        .size(TILE)
        .mesh_surface(move || MeshSurface {
            mesh: Arc::clone(&mesh),
            transform: place,
            material: material.clone(),
            casts_shadow: false,
            solid: false,
        });
    Box(pane.background(color), BoxSpec::default(), || {});
}

// A scene over a green ground and under a black stripe. Its two squares cut
// through each other, so each hides a half of the other. A blue glass that bends
// nothing stands before the right edge of the blue square.
#[composable]
fn CrossedPanes(top: f32, multisample: Multisample) {
    let ground = Modifier::empty().offset(0.0, top);
    let ground = ground
        .size(Size::new(300.0, 300.0))
        .background(Color::GREEN);
    let scene = ground.scene3d(move || Scene3d {
        camera: Camera::look_at(
            Vec3::new(150.0, 150.0, -900.0),
            Vec3::new(150.0, 150.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            900.0,
        ),
        light: None,
        eye: None,
        multisample,
    });
    Box(scene, BoxSpec::default(), || {
        let middle = Vec3::new(150.0, 150.0, 0.0);
        Pane(Color::RED, Material::Emissive, (200.0, 0.6, middle));
        Pane(Color::BLUE, Material::Emissive, (200.0, -0.6, middle));
        let glass = space::Glass {
            index: 1.0,
            thickness: 0.0,
            tint: Color::BLUE,
        };
        let before = Vec3::new(225.0, 150.0, -100.0);
        Pane(
            Color::TRANSPARENT,
            Material::Glass(glass),
            (50.0, 0.0, before),
        );
    });
    let stripe = Modifier::empty().offset(0.0, top + 200.0);
    let stripe = stripe.size(Size::new(300.0, 10.0)).background(Color::BLACK);
    Box(stripe, BoxSpec::default(), || {});
}

// Asks for every frame and changes nothing in it.
#[composable]
fn FrameLoop() {
    LaunchedEffect((), async move |scope| {
        while scope.is_active() {
            scope.with_frame_nanos(|_| {}).await;
        }
    });
}

#[wasm_bindgen]
pub async fn run_app(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, AllEffects).await
}

#[wasm_bindgen]
pub async fn run_app_in_frame_loop(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, || {
        FrameLoop();
        AllEffects();
    })
    .await
}

// All effects under a tile that moves in every frame.
#[composable]
fn EffectsInMotion() {
    let along = rememberMutableStateOf(|| 0.0f32);
    LaunchedEffect((), async move |scope| {
        while scope.is_active() {
            scope.with_frame_nanos(|_| {}).await;
            along.set((along.get() + 1.0) % 200.0);
        }
    });
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        Tile(Modifier::empty().graphics_layer(move || GraphicsLayer {
            translation_x: along.get(),
            ..GraphicsLayer::default()
        }));
        AllEffects();
    });
}

#[wasm_bindgen]
pub async fn run_app_in_motion(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, EffectsInMotion).await
}

#[wasm_bindgen]
pub async fn run_app_glass_first(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, || GlassFirst(false)).await
}

#[wasm_bindgen]
pub async fn run_app_later_screen(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, || GlassFirst(true)).await
}

#[wasm_bindgen]
pub async fn run_app_paths(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, Paths).await
}

#[wasm_bindgen]
pub async fn run_app_crossed_panes(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, || {
        Box(Modifier::empty(), BoxSpec::default(), || {
            CrossedPanes(0.0, Multisample::Off);
            CrossedPanes(300.0, Multisample::X4);
        });
    })
    .await
}

#[wasm_bindgen]
pub async fn run_app_glass_first_in_frame_loop(canvas_id: &str) -> Result<(), JsValue> {
    run(canvas_id, || {
        FrameLoop();
        GlassFirst(false);
    })
    .await
}

async fn run(canvas_id: &str, content: impl FnMut() + 'static) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    wasm_logger::init(wasm_logger::Config::new(log::Level::Warn));
    cranpose_render_wgpu::list_first_screen_stages();
    AppLauncher::new()
        .with_fonts(&[FONT])
        .run_web(canvas_id, content)
        .await
}

// The stages of the shaders that the page built since the last call, a line
// each: `|CANVAS|MODULE|VERTEX|FRAGMENT|CONSTANTS`.
#[wasm_bindgen]
pub fn built_stages() -> String {
    let built = cranpose_render_wgpu::first_screen_stages(None, "");
    cranpose_render_wgpu::list_first_screen_stages();
    built
}
