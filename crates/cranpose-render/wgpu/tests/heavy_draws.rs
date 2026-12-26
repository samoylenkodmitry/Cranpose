//! An app's shader that takes the GPU too long for one submit draws in rows
//! with a submit each. The picture stays the picture of one draw.

use std::{cell::Cell, fs, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::{
    CapturedFrame, RenderStatsSnapshot, WgpuRenderer, pipeline_disk_cache::seed,
};
use cranpose_ui::{
    Box, BoxSpec, Color, Modifier, Size, composable,
    space::{Camera, Light, Mat4, Material, Mesh, MeshSurface, Multisample, Scene3d, Vec3},
};
use cranpose_ui_graphics::{
    BlendMode, CompositingStrategy, GraphicsLayer, LayerShape, RUNTIME_SHADER_PRELUDE_WGSL,
    RenderEffect, RoundedCornerShape, RuntimeShader,
};

use crate::{pipeline_cache_lifecycle::CacheFiles, support};

thread_local! {
    pub(crate) static PHASE: Cell<Option<MutableState<f32>>> = const { Cell::new(None) };
    // Where a card stands that no shader reads.
    pub(crate) static AWAY: Cell<Option<MutableState<f32>>> = const { Cell::new(None) };
    // The width of the painted layer.
    pub(crate) static SPAN: Cell<Option<MutableState<f32>>> = const { Cell::new(None) };
}

pub(crate) const WIDTH: u32 = 480;
pub(crate) const HEIGHT: u32 = 360;

// Where a page draws with the shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Page {
    // Nowhere. The layer of the next page shows its content.
    Bare,
    // On a layer between a page and a card that covers a part of it.
    Layer,
    // There too, by a shader that may draw in the page's own pass.
    Tail,
    // On two faint boxes without content, which share a texture.
    Swatches,
    // As the last of a chain that starts with a blur.
    Chain,
    // On what lies beneath three panes.
    Backdrops,
    // On the content of a mesh in a multisampled scene.
    Space,
    // On a layer whose light adds to the page, cut to a rounded shape.
    Added,
    // On a layer that takes its shape out of the group around it.
    CutOut,
}

pub(crate) const PAGES: [Page; 8] = [
    Page::Layer,
    Page::Tail,
    Page::Swatches,
    Page::Chain,
    Page::Backdrops,
    Page::Space,
    Page::Added,
    Page::CutOut,
];

// Two loops around the shader's work run it once. The module of a light shader
// tells that, the module of a heavy one leaves it open and the module of a
// bounded one tells the most rounds there may be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Weight {
    Light,
    Bounded,
    Heavy,
    // A heavy one that also takes the GPU some tenths of a second.
    Slow,
}

// The rounds of a slow one, which leave the picture as it is.
const IDLE_ROUNDS: f32 = 16_000.0;

fn shader(page: Page, weight: Weight, opacity: f32, phase: f32) -> RuntimeShader {
    // A shader that reads its position in the target draws in a pass of its own.
    let pixel = match page {
        Page::Layer | Page::Chain | Page::Space => "input.position.xy",
        _ => "floor(input.uv * region.zw)",
    };
    // A layer that is cut out shows no color but how solid it is.
    let solid = match page {
        Page::CutOut => "clamp(painted.r, 0.0, 1.0)",
        _ => "1.0",
    };
    let bound = match weight {
        Weight::Light => "1",
        Weight::Bounded => "min(i32(u[0].x), 2)",
        Weight::Heavy | Weight::Slow => "i32(u[0].x)",
    };
    let idle = match weight {
        Weight::Slow => {
            "for (var idle = 0; idle < i32(u[1].x); idle++) {
                grain += sin(pixel.x * f32(idle)) * u[1].y;
            }"
        }
        _ => "",
    };
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
        @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
            let whole = vec2<f32>(textureDimensions(input_texture));
            let told = u[59];
            let region = select(vec4<f32>(0.0, 0.0, whole), told, told.z > 0.5);
            let at = (region.xy + input.uv * region.zw) / whole;
            let below = textureSampleLevel(input_texture, input_sampler, at, 0.0);
            let pixel = {pixel};
            var grain = 0.0;
            for (var once = 0; once < {bound}; once++) {{
                for (var again = 0; again < {bound}; again++) {{
                    for (var wave = 0; wave < i32(u[0].z); wave++) {{
                        let turn = pixel.x * 0.31 + pixel.y * f32(wave);
                        grain += sin(turn + u[0].w);
                    }}
                }}
            }}
            {idle}
            let ink = vec3<f32>(grain * 0.1 + 0.5, input.uv);
            let painted = mix(ink, below.rgb, 0.5);
            return vec4<f32>(painted, 1.0) * {solid} * u[0].y;
        }}"
    ));
    for (slot, value) in [1.0, opacity, 3.0, phase, IDLE_ROUNDS]
        .into_iter()
        .enumerate()
    {
        shader.set_float(slot, value);
    }
    shader
}

fn sized(width: f32, height: f32) -> Modifier {
    Modifier::empty().size(Size { width, height })
}

#[composable]
fn Card(at: (f32, f32), size: (f32, f32), color: Color) {
    let card = sized(size.0, size.1)
        .background(color)
        .rounded_corners(12.0);
    Box(
        Modifier::empty().offset(at.0, at.1).then(card),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn Painted(effect: Option<RenderEffect>) {
    PaintedLayer(GraphicsLayer {
        render_effect: effect,
        ..GraphicsLayer::default()
    });
}

#[composable]
fn PaintedLayer(layer: GraphicsLayer) {
    let span = rememberMutableStateOf(|| 400.0f32);
    SPAN.with(|slot| slot.set(Some(span)));
    Box(
        Modifier::empty()
            .offset(30.0, 20.0)
            .then(sized(span.get(), 300.0))
            .graphics_layer_value(layer)
            .background(Color(0.9, 0.8, 0.2, 1.0)),
        BoxSpec::default(),
        || {
            Card((20.0, 30.0), (150.0, 90.0), Color(0.1, 0.4, 0.9, 1.0));
            Card((90.0, 140.0), (260.0, 120.0), Color(0.8, 0.2, 0.3, 1.0));
        },
    );
}

// A layer that is faint and cut to a rounded shape as well.
fn blended(effect: RenderEffect, blend_mode: BlendMode) -> GraphicsLayer {
    GraphicsLayer {
        render_effect: Some(effect),
        blend_mode,
        alpha: 0.7,
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(60.0)),
        ..GraphicsLayer::default()
    }
}

#[composable]
fn PaintedMesh(effect: RenderEffect) {
    let size = Size {
        width: WIDTH as f32,
        height: HEIGHT as f32,
    };
    let scene = Modifier::empty().size(size).scene3d(|| Scene3d {
        camera: Camera::look_at(
            Vec3::new(0.0, 0.0, -800.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
            600.0,
        ),
        light: Some(Light {
            direction: Vec3::new(1.0, 0.0, 1.0),
            ambient: 0.4,
            shadows: true,
            size: 0.0,
        }),
        eye: None,
        multisample: Multisample::X4,
    });
    Box(scene, BoxSpec::default(), move || {
        let effect = effect.clone();
        let mesh = Arc::new(Mesh::sphere(48, 24));
        let ball = Mat4::scaling(Vec3::new(190.0, 190.0, 190.0));
        let surface = Modifier::empty()
            .required_size(size)
            .mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&mesh),
                transform: ball,
                material: Material::Lit,
                casts_shadow: true,
                solid: true,
            });
        Box(surface, BoxSpec::default(), move || {
            Painted(Some(effect.clone()));
        });
    });
}

#[composable]
fn Scene(page: Page, weight: Weight, opacity: f32) {
    let phase = rememberMutableStateOf(|| 0.0f32);
    PHASE.with(|slot| slot.set(Some(phase)));
    let paint = move || {
        let mut shader = shader(page, weight, opacity, phase.get());
        shader.set_batched_source(page == Page::Backdrops);
        RenderEffect::runtime_shader(shader)
    };
    let away = rememberMutableStateOf(|| 0.0f32);
    AWAY.with(|slot| slot.set(Some(away)));
    let ground = Color(0.2, 0.3, 0.25, 1.0);
    Box(
        sized(WIDTH as f32, HEIGHT as f32).background(ground),
        BoxSpec::default(),
        move || {
            Card((10.0, 10.0), (300.0, 200.0), Color(0.95, 0.95, 0.9, 1.0));
            match page {
                Page::Bare => Painted(None),
                Page::Layer | Page::Tail => Painted(Some(paint())),
                Page::Swatches => {
                    for swatch in 0..2 {
                        let layer = GraphicsLayer {
                            render_effect: Some(paint()),
                            alpha: 0.9,
                            ..GraphicsLayer::default()
                        };
                        Box(
                            Modifier::empty()
                                .offset(30.0, 20.0 + 160.0 * swatch as f32)
                                .then(sized(400.0, 150.0))
                                .graphics_layer_value(layer),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                }
                Page::Chain => Painted(Some(RenderEffect::blur(4.0).then(paint()))),
                Page::Backdrops => {
                    for pane in 0..3 {
                        Box(
                            Modifier::empty()
                                .offset(20.0 + 40.0 * pane as f32, 10.0 + 115.0 * pane as f32)
                                .then(sized(340.0, 105.0))
                                .backdrop_effect(paint()),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                }
                Page::Space => PaintedMesh(paint()),
                Page::Added => PaintedLayer(blended(paint(), BlendMode::Plus)),
                Page::CutOut => {
                    let group = GraphicsLayer {
                        compositing_strategy: CompositingStrategy::Offscreen,
                        ..GraphicsLayer::default()
                    };
                    let layer = blended(paint(), BlendMode::DstOut);
                    Box(
                        sized(WIDTH as f32, HEIGHT as f32).graphics_layer_value(group),
                        BoxSpec::default(),
                        move || {
                            Card((50.0, 60.0), (380.0, 180.0), Color(0.7, 0.2, 0.9, 1.0));
                            PaintedLayer(layer.clone());
                        },
                    );
                }
            }
            Card((200.0, 160.0), (160.0, 90.0), Color(0.3, 0.8, 0.5, 1.0));
            Card((445.0, away.get()), (30.0, 40.0), Color(0.9, 0.5, 0.1, 1.0));
        },
    );
}

pub(crate) type Shown = (Page, Weight, f32);

pub(crate) fn shell(
    renderer: WgpuRenderer,
    (page, weight, opacity): Shown,
) -> AppShell<WgpuRenderer> {
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        move || Scene(page, weight, opacity),
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell.update();
    shell
}

// The first frame of `shown`, whose shaders no draw has timed yet.
fn first_frame(shown: Shown) -> (RenderStatsSnapshot, CapturedFrame) {
    let (_lock, renderer) = support::headless_renderer_parts().expect("the test needs a GPU");
    support::update_and_capture(&mut shell(renderer, shown), WIDTH, HEIGHT)
}

// Some GPUs blend a color into a page before they round it. A heavy draw rounds
// in its own texture first, so its colors may be one step off.
pub(crate) fn assert_same(told: &str, light: &[u8], heavy: &[u8]) {
    let differing = support::pixels_differing_beyond(WIDTH, light, heavy, 1);
    assert!(
        differing.is_empty(),
        "{told}: {}",
        support::describe_differing(&differing)
    );
}

#[test]
fn a_draw_too_long_for_one_submit_keeps_its_picture() {
    let see_through = PAGES.map(|page| (page, 0.6));
    for (page, opacity) in PAGES.map(|page| (page, 1.0)).into_iter().chain(see_through) {
        let (whole, picture) = first_frame((page, Weight::Light, opacity));
        assert!(
            support::distinct_colors(&picture.pixels) > 100,
            "{page:?} shows its shader"
        );
        let (split, cut) = first_frame((page, Weight::Heavy, opacity));
        assert!(
            split.submit_count > whole.submit_count + 1,
            "{page:?}: {split:?}"
        );
        let told = format!("{page:?} at {opacity} in {} submits", split.submit_count);
        assert_same(&told, &picture.pixels, &cut.pixels);
    }
}

// The submits and the picture of each frame while the shader changes.
fn changing_frames(renderer: WgpuRenderer, weight: Weight) -> Vec<(u32, Vec<u8>)> {
    let mut shell = shell(renderer, (Page::Backdrops, weight, 1.0));
    let phase = PHASE.with(Cell::get).expect("the page is composed");
    let frames = (0..6u8).map(|frame| {
        shell.debug_enter_app_context(|| phase.set(f32::from(frame)));
        let (stats, frame) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
        (stats.submit_count, frame.pixels)
    });
    frames.collect()
}

#[test]
fn a_draw_that_proved_fast_is_one_submit_again() {
    let _lock = support::gpu_test_lock();
    let frames = |weight| {
        let renderer = support::headless_renderer_beside_locked().expect("the test needs a GPU");
        changing_frames(renderer, weight)
    };
    let (light, heavy) = (frames(Weight::Light), frames(Weight::Heavy));
    assert_ne!(light[0].1, light[5].1, "each frame draws the shader anew");
    assert!(heavy[0].0 > light[0].0 + 1, "no draw told its time yet");
    let settled = heavy[5].0;
    assert_eq!(settled, light[5].0, "three rounds a pixel are fast");
    assert_same("the last frame", &light[5].1, &heavy[5].1);
}

#[test]
fn a_start_takes_the_pace_that_an_earlier_one_told_of_the_same_driver() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("paces.bin");
    let first_submits = || {
        let renderer = support::headless_renderer_beside_locked().expect("the test needs a GPU");
        changing_frames(renderer, Weight::Heavy)[0].0
    };
    let untold = first_submits();
    let told = first_submits();
    assert!(told < untold, "{told}: the shader is fast, not {untold}");
    let records = fs::read(&cache).expect("the records of both starts");
    fs::remove_file(&cache).expect("a fresh install has no records");
    seed(&cache, records, false);
    assert_eq!(first_submits(), untold, "another driver told the pace");
}

#[test]
fn a_heavy_draw_over_still_content_is_kept() {
    // The draws of the shader and the picture of each frame while a card moves
    // that the shader does not read.
    let frames = |page, weight| {
        let (_lock, renderer) = support::headless_renderer_parts().expect("the test needs a GPU");
        let mut shell = shell(renderer, (page, weight, 0.6));
        let away = AWAY.with(Cell::get).expect("the page is composed");
        let frames = (0..4u8).map(|frame| {
            shell.debug_enter_app_context(|| away.set(f32::from(frame) * 30.0));
            let (stats, frame) = support::update_and_capture(&mut shell, WIDTH, HEIGHT);
            (stats.effect_applies, frame.pixels)
        });
        frames.collect::<Vec<_>>()
    };
    for page in [Page::Layer, Page::Tail, Page::Chain, Page::Backdrops] {
        let (light, heavy) = (frames(page, Weight::Light), frames(page, Weight::Heavy));
        assert!(light[0].1 != light[3].1, "{page:?}: the card moves");
        assert!(heavy[0].0 > 0, "{page:?}: the first frame draws the shader");
        for (at, (light, heavy)) in light.iter().zip(&heavy).enumerate() {
            assert_same(&format!("{page:?} in frame {at}"), &light.1, &heavy.1);
        }
        // What the first draw told of the GPU's pace moves no kept picture.
        let again = heavy[1..].iter().map(|frame| frame.0).collect::<Vec<_>>();
        assert_eq!(again, [0; 3], "{page:?}: later frames draw no shader");
    }
}
