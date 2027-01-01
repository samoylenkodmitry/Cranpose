//! A launch builds the pipelines an earlier launch's first screen drew with
//! before its own first frame, which then builds none and draws what the
//! earlier launch drew. A web page does this with the records its build
//! embeds; records another backend or another layout of pipeline keys wrote
//! build nothing, and of sets drawn at several sizes the one nearest the
//! launch's own builds.

use std::time::Duration;

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{CompileHoldGuard, pipelines_created, pipelines_created_off_frame};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, CornerRadii, DrawPrimitive, DrawScope, DrawScopeDefault,
    DrawStyle, GraphicsLayer, LayerShape, Path, Point, Rect, RoundedCornerShape, Size, Stroke,
    StrokeCap, StrokeJoin,
};

use crate::support;

pub(crate) const WIDTH: u32 = 160;
pub(crate) const HEIGHT: u32 = 64;

/// Past the two seconds a renderer's first screen lasts after its first
/// frame, when it starts reporting what that screen drew with.
const FIRST_SCREEN_ENDED: Duration = Duration::from_millis(2100);

/// The bytes after a set's tag, which name the layout of its pipeline keys,
/// and the byte after them, which names the backend that drew it.
const KEY_LAYOUT: std::ops::Range<usize> = 4..12;
const BACKEND: usize = 12;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// A rounded card with a border and a label beside a plain bar.
fn screen() -> LayerNode {
    let card = |stroke: Option<Stroke>, color: Color| {
        support::draw_node(
            DrawPrimitive::RoundRect {
                rect: rect(6.0, 6.0, 52.0, 52.0),
                brush: Brush::solid(color),
                radii: CornerRadii::uniform(10.0),
                stroke,
            },
            None,
        )
    };
    let children: Vec<RenderNode> = vec![
        support::solid_rect(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), Color::BLACK),
        card(None, Color(0.2, 0.5, 0.9, 1.0)),
        card(
            Some(Stroke {
                width: 2.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
            }),
            Color::WHITE,
        ),
        support::solid_rect(rect(66.0, 44.0, 88.0, 6.0), Color(0.9, 0.3, 0.2, 1.0)),
        support::text_node(3, "Cranpose", rect(66.0, 10.0, 90.0, 24.0), 16.0),
    ];
    support::page_graph(WIDTH, HEIGHT, children)
}

/// A screen of one gradient bar, which draws with none of [`screen`]'s
/// pipelines but the plain page's.
fn gradient_screen(width: u32, height: u32) -> LayerNode {
    let bar = support::brush_rect(
        rect(0.0, 0.0, width as f32, 12.0),
        Brush::linear_gradient(vec![Color::WHITE, Color(0.2, 0.5, 0.9, 1.0)]),
    );
    support::page_graph(width, height, vec![bar])
}

/// The pipelines a fresh renderer, given `records` before its first frame,
/// builds while it draws the screen, and what it draws. An empty page drawn
/// first builds what every capture draws with.
fn first_frame_after(records: &[u8]) -> (u64, Vec<u8>) {
    first_frame_after_at(records, (WIDTH, HEIGHT))
}

/// [`first_frame_after`] for a launch whose target is `viewport` logical
/// pixels.
fn first_frame_after_at(records: &[u8], viewport: (u32, u32)) -> (u64, Vec<u8>) {
    let mut renderer = support::LockedRenderer::beside_locked().expect("a later renderer");
    renderer.build_first_screen_pipelines(records, viewport);
    support::capture_graph(
        &mut renderer,
        &support::page_graph(WIDTH, HEIGHT, Vec::new()),
        WIDTH,
        HEIGHT,
    );
    let built = pipelines_created();
    let frame = support::capture_graph(&mut renderer, &screen(), WIDTH, HEIGHT);
    (pipelines_created() - built, frame.pixels)
}

// Draws `graph` until two frames in a row ask for no further pipeline. A frame
// that draws everything may still ask for some that draw the same picture
// faster. The frame that finds them built lets the next one draw with them.
fn draw_until_nothing_new(renderer: &mut support::LockedRenderer, graph: &LayerNode) {
    let mut quiet_frames = 0;
    while quiet_frames < 2 {
        let built = pipelines_created_off_frame();
        support::capture_graph_settled(renderer, graph, WIDTH, HEIGHT);
        support::wait_for_background_compiler_idle();
        quiet_frames = if pipelines_created_off_frame() == built {
            quiet_frames + 1
        } else {
            0
        };
    }
}

#[test]
fn a_launch_given_an_earlier_first_screen_draws_its_first_frame_with_pipelines_built_before_it() {
    let Ok(mut earlier) = support::headless_renderer() else {
        return;
    };
    let drawn = support::capture_graph(&mut earlier, &screen(), WIDTH, HEIGHT);
    assert!(
        earlier.first_screen_pipelines().is_none(),
        "the first screen lasts past the first frame"
    );
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let records = earlier
        .first_screen_pipelines()
        .expect("the first screen ended");

    let (unrecorded, _) = first_frame_after(&[]);
    assert!(
        unrecorded > 0,
        "without records the first frame builds its pipelines"
    );

    let (built, pixels) = first_frame_after(&records);
    assert_eq!(built, 0, "with them it builds none");
    assert!(
        pixels == drawn.pixels,
        "and draws what the earlier launch drew"
    );

    let mut other_layout = records.clone();
    other_layout[KEY_LAYOUT].copy_from_slice(b"CPKEY000");
    let mut other_backend = records;
    other_backend[BACKEND] ^= 1;
    for (stale, what) in [
        (other_layout, "another layout of pipeline keys"),
        (other_backend, "another backend"),
    ] {
        assert_eq!(
            first_frame_after(&stale).0,
            unrecorded,
            "records written by {what} build nothing"
        );
    }
}

#[test]
fn bytes_that_open_no_first_screen_build_nothing() {
    let Ok(mut renderer) = support::headless_renderer() else {
        return;
    };
    let built = pipelines_created();
    renderer.build_first_screen_pipelines(b"no first screen", (WIDTH, HEIGHT));
    renderer.build_first_screen_pipelines(b"CPF3", (WIDTH, HEIGHT));
    assert_eq!(pipelines_created(), built);
}

#[test]
fn a_launch_builds_the_first_screen_recorded_nearest_its_size() {
    let Ok(mut small) = support::headless_renderer() else {
        return;
    };
    let mut large = support::LockedRenderer::beside_locked().expect("a second renderer");
    support::capture_graph(&mut small, &screen(), WIDTH, HEIGHT);
    support::capture_graph(
        &mut large,
        &gradient_screen(WIDTH * 4, HEIGHT * 4),
        WIDTH * 4,
        HEIGHT * 4,
    );
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let mut records = large
        .first_screen_pipelines()
        .expect("the large first screen ended");
    records.extend(
        small
            .first_screen_pipelines()
            .expect("the small first screen ended"),
    );

    assert_eq!(
        first_frame_after_at(&records, (WIDTH, HEIGHT)).0,
        0,
        "a launch at the small size builds the small screen's set"
    );
    assert!(
        first_frame_after_at(&records, (WIDTH * 3, HEIGHT * 3)).0 > 0,
        "a launch nearer the large size builds the gradient's set instead"
    );
}

// A computer under load draws a first screen in parts, some of them more than two
// seconds after its first frame. A run that records it waits for them all.
#[test]
fn a_recorded_first_screen_lasts_until_it_draws_with_nothing_new() {
    const PART: Duration = Duration::from_millis(1500);
    let Ok(mut recorded) = support::headless_renderer() else {
        return;
    };
    let clock = cranpose_render_wgpu::pipeline_disk_cache::FirstScreenClock::install();
    recorded.settle_first_screen();
    support::capture_graph(
        &mut recorded,
        &gradient_screen(WIDTH, HEIGHT),
        WIDTH,
        HEIGHT,
    );
    clock.advance(PART);
    support::capture_graph(&mut recorded, &screen(), WIDTH, HEIGHT);
    clock.advance(PART);
    assert!(
        recorded.first_screen_pipelines().is_none(),
        "the first screen ends although its last part came late"
    );
    support::capture_graph(&mut recorded, &screen(), WIDTH, HEIGHT);
    clock.advance(PART);
    let records = recorded
        .first_screen_pipelines()
        .expect("a frame that draws with nothing new holds the first screen no longer");
    assert_eq!(
        first_frame_after(&records).0,
        0,
        "a launch builds the late part ahead of its first frame"
    );
}

// A computer without a GPU may take longer for one frame than a first screen
// lasts. A run that records it waits for what that frame left out.
#[test]
fn a_recorded_first_screen_outlasts_a_slow_frame_that_left_draws_out() {
    const SLOW_FRAME: Duration = Duration::from_secs(5);
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("slow-recording-run.bin");
    let Ok(mut recorded) = support::LockedRenderer::beside_locked_compiling_in_background() else {
        return;
    };
    let clock = cranpose_render_wgpu::pipeline_disk_cache::FirstScreenClock::install();
    recorded.settle_first_screen();
    let hold = CompileHoldGuard::install();
    support::capture_graph(&mut recorded, &screen(), WIDTH, HEIGHT);
    clock.advance(SLOW_FRAME);
    assert!(
        recorded.first_screen_pipelines().is_none(),
        "the first screen ends although its frame left draws out"
    );
    drop(hold);
    draw_until_nothing_new(&mut recorded, &screen());
    clock.advance(SLOW_FRAME);
    let records = recorded
        .first_screen_pipelines()
        .expect("a frame that draws everything lets the first screen end");
    assert_eq!(
        first_frame_after(&records).0,
        0,
        "a launch builds what the slow frame left out ahead of its first frame"
    );
}

// A phone and a desktop window can have as many device pixels: the launch
// builds the set drawn at its own logical size.
#[test]
fn a_launch_picks_the_first_screen_by_its_logical_size() {
    const DENSITY: u32 = 4;
    let Ok(mut dense) = support::headless_renderer() else {
        return;
    };
    let backend = dense
        .try_device()
        .expect("GPU initialized")
        .adapter_info()
        .backend;
    let mut wide = support::LockedRenderer::beside_locked().expect("a second renderer");
    let device = (WIDTH * DENSITY, HEIGHT * DENSITY);
    support::capture_graph_with_scale(&mut dense, &screen(), device.0, device.1, DENSITY as f32);
    let gradient = gradient_screen(device.0, device.1);
    support::capture_graph(&mut wide, &gradient, device.0, device.1);
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let [dense, wide] =
        [dense, wide].map(|renderer| renderer.first_screen_pipelines().expect("the screen ended"));

    let picks = |records: &[u8], drawn: &[u8], viewport| {
        cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            records, drawn, backend, viewport,
        )
    };
    for records in [[&dense[..], &wide].concat(), [&wide[..], &dense].concat()] {
        for (viewport, own, other) in [((WIDTH, HEIGHT), &dense, &wide), (device, &wide, &dense)] {
            assert!(
                picks(&records, own, viewport),
                "a launch at {viewport:?} logical pixels builds the screen drawn there"
            );
            assert!(
                !picks(&records, other, viewport),
                "a launch at {viewport:?} logical pixels builds no other screen"
            );
        }
    }
}

fn liquid_glass_screen() -> LayerNode {
    use cranpose_render_common::graph::ProjectiveTransform;
    use cranpose_ui_graphics::{
        GLASS_ACTIVITY_UNIFORM, GLASS_EFFECT_DENSITY_UNIFORM, GLASS_REFRACTION_CURVE_UNIFORM,
        GLASS_TRANSMISSION_REFRACTION_UNIFORM, GraphicsLayer, LIQUID_GLASS_WGSL, RenderEffect,
        RuntimeShader, specialize_liquid_glass,
    };

    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    shader.set_float2(0, WIDTH as f32, HEIGHT as f32);
    shader.set_float2(2, WIDTH as f32 * 0.5, HEIGHT as f32 * 0.5);
    shader.set_float2(4, WIDTH as f32 - 8.0, HEIGHT as f32 - 8.0);
    shader.set_float(6, 12.0);
    shader.set_float(9, 0.34);
    shader.set_float(GLASS_REFRACTION_CURVE_UNIFORM, 0.25);
    shader.set_float(11, 0.7);
    shader.set_float4(14, 0.9, 0.95, 1.0, 0.16);
    shader.set_float(18, 1.0);
    shader.set_float(24, 1.0);
    shader.set_float(GLASS_TRANSMISSION_REFRACTION_UNIFORM, 1.0);
    shader.set_float(GLASS_EFFECT_DENSITY_UNIFORM, 1.0);
    shader.set_float(GLASS_ACTIVITY_UNIFORM, 1.0);
    shader.set_position_independent(true);
    specialize_liquid_glass(&mut shader);

    let full = rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32);
    let layer = crate::shared_test_support::layer_node(
        full,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(full, Color(0.15, 0.35, 0.75, 1.0))],
    );
    support::page_graph(WIDTH, HEIGHT, vec![RenderNode::Layer(Box::new(layer))])
}

#[test]
fn a_launch_given_first_screen_records_builds_builtin_runtime_shaders_ahead() {
    let Ok(mut earlier) = support::headless_renderer() else {
        return;
    };
    let glass = liquid_glass_screen();
    let drawn = support::capture_graph(&mut earlier, &glass, WIDTH, HEIGHT);
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let records = earlier
        .first_screen_pipelines()
        .expect("the first screen ended");

    let mut later = support::LockedRenderer::beside_locked().expect("a later renderer");
    later.build_first_screen_pipelines(&records, (WIDTH, HEIGHT));
    support::capture_graph(
        &mut later,
        &support::page_graph(WIDTH, HEIGHT, Vec::new()),
        WIDTH,
        HEIGHT,
    );
    let built_before = pipelines_created();
    let frame = support::capture_graph(&mut later, &glass, WIDTH, HEIGHT);
    let built_after = pipelines_created();
    drop(later);
    assert_eq!(
        built_after - built_before,
        0,
        "first-screen runtime shader pipelines (Liquid Glass) must be built ahead of Frame 0"
    );
    assert_eq!(frame.pixels, drawn.pixels);
}

#[test]
fn merging_first_screen_records_keeps_distinct_viewports_and_replaces_match() {
    let Ok(mut small) = support::headless_renderer() else {
        return;
    };
    let mut large = support::LockedRenderer::beside_locked().expect("a second renderer");
    let mut small_gradient = support::LockedRenderer::beside_locked().expect("a third renderer");
    support::capture_graph(&mut small, &screen(), WIDTH, HEIGHT);
    support::capture_graph(
        &mut large,
        &gradient_screen(WIDTH * 4, HEIGHT * 4),
        WIDTH * 4,
        HEIGHT * 4,
    );
    support::capture_graph(
        &mut small_gradient,
        &gradient_screen(WIDTH, HEIGHT),
        WIDTH,
        HEIGHT,
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let small_bytes = small.first_screen_pipelines().expect("small recorded");
    let large_bytes = large.first_screen_pipelines().expect("large recorded");
    drop(large);
    let replaced_small = small_gradient
        .first_screen_pipelines()
        .expect("replacement small recorded");
    drop(small_gradient);

    let mut stale = small_bytes.clone();
    stale[KEY_LAYOUT.start] ^= 0xff;
    let combined = cranpose_render_wgpu::WgpuRenderer::merge_first_screen_pipelines(
        &cranpose_render_wgpu::WgpuRenderer::merge_first_screen_pipelines(&stale, &small_bytes),
        &large_bytes,
    );
    assert_eq!(first_frame_after_at(&combined, (WIDTH, HEIGHT)).0, 0);
    assert_eq!(
        combined.len(),
        small_bytes.len() + large_bytes.len(),
        "stale layout bytes must be dropped while keeping both live viewports"
    );

    let updated = cranpose_render_wgpu::WgpuRenderer::merge_first_screen_pipelines(
        &combined,
        &replaced_small,
    );
    assert_eq!(
        updated.len(),
        large_bytes.len() + replaced_small.len(),
        "re-recording one viewport must replace only its section"
    );
    assert!(
        first_frame_after_at(&updated, (WIDTH, HEIGHT)).0 > 0,
        "the replaced small viewport now holds the gradient set"
    );
}

#[test]
fn visited_pipelines_merge_after_first_screen_and_warm_in_background() {
    let Ok(mut session_one) = support::headless_renderer() else {
        return;
    };
    let mut session_two = support::LockedRenderer::beside_locked().expect("a second renderer");
    support::capture_graph(&mut session_one, &screen(), WIDTH, HEIGHT);
    support::capture_graph(&mut session_two, &screen(), WIDTH, HEIGHT);
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    assert!(
        session_one.visited_pipelines(&[]).is_none(),
        "a single-screen launch writes no visited-screen record"
    );

    let rev_before = session_one.pipeline_record_revision();
    let second_screen = gradient_screen(WIDTH, HEIGHT);
    let expected = support::capture_graph(&mut session_one, &second_screen, WIDTH, HEIGHT);
    assert!(session_one.pipeline_record_revision() > rev_before);
    let first_bytes = session_one
        .first_screen_pipelines()
        .expect("first screen recorded");
    let visited = session_one
        .visited_pipelines(&[])
        .expect("post-first-screen pipelines recorded");
    assert_eq!(
        session_two.visited_pipelines(&visited).as_deref(),
        Some(visited.as_slice()),
        "revisiting only the first screen keeps earlier visited-screen records"
    );

    let mut wrong_backend = visited.clone();
    wrong_backend[BACKEND] ^= 0xff;
    let mut isolated = support::LockedRenderer::beside_locked_compiling_in_background()
        .expect("a renderer for wrong backend check");
    let before_wrong = pipelines_created();
    isolated.warm_visited_pipelines(&wrong_backend);
    assert!(isolated.wait_for_background_pipelines(Duration::from_secs(10)));
    assert_eq!(pipelines_created(), before_wrong);
    drop(isolated);

    let mut unwarmed = support::LockedRenderer::beside_locked().expect("an unwarmed renderer");
    unwarmed.build_first_screen_pipelines(&first_bytes, (WIDTH, HEIGHT));
    support::capture_graph(
        &mut unwarmed,
        &support::page_graph(WIDTH, HEIGHT, Vec::new()),
        WIDTH,
        HEIGHT,
    );
    let unwarmed_before = pipelines_created();
    support::capture_graph(&mut unwarmed, &second_screen, WIDTH, HEIGHT);
    assert!(
        pipelines_created() > unwarmed_before,
        "without visited-screen warming the second screen must build a new pipeline"
    );
    drop(unwarmed);

    let mut warmed = support::LockedRenderer::beside_locked_compiling_in_background()
        .expect("a renderer compiling in background");
    warmed.build_first_screen_pipelines(&first_bytes, (WIDTH, HEIGHT));
    warmed.warm_visited_pipelines(&visited);
    assert!(warmed.wait_for_background_pipelines(Duration::from_secs(15)));
    support::capture_graph(
        &mut warmed,
        &support::page_graph(WIDTH, HEIGHT, Vec::new()),
        WIDTH,
        HEIGHT,
    );
    let built_before = pipelines_created();
    let drawn = support::capture_graph(&mut warmed, &second_screen, WIDTH, HEIGHT);
    drop(warmed);
    let built_after = pipelines_created();
    assert_eq!(
        built_after - built_before,
        0,
        "warmed visited-screen pipelines must already be ready on the next launch"
    );
    assert_eq!(drawn.pixels, expected.pixels);
}

#[test]
fn first_screen_pipelines_covered_detects_matching_and_missing_entries() {
    let Ok(mut earlier) = support::headless_renderer() else {
        return;
    };
    let backend = earlier
        .try_device()
        .expect("GPU initialized")
        .adapter_info()
        .backend;
    let mut gradient = support::LockedRenderer::beside_locked().expect("gradient renderer");
    support::capture_graph(&mut earlier, &screen(), WIDTH, HEIGHT);
    support::capture_graph(
        &mut gradient,
        &gradient_screen(WIDTH, HEIGHT),
        WIDTH,
        HEIGHT,
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let base = earlier
        .first_screen_pipelines()
        .expect("base first screen ended");
    let extra = gradient
        .first_screen_pipelines()
        .expect("gradient first screen ended");
    drop(gradient);
    drop(earlier);

    assert!(
        cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &base,
            &base,
            backend,
            (WIDTH, HEIGHT),
        ),
        "identical embedded and recorded sets must be reported as covered"
    );
    assert!(
        !cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &[],
            &base,
            backend,
            (WIDTH, HEIGHT),
        ),
        "empty embedded records cannot cover a recorded first screen"
    );
    assert!(
        !cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &base,
            &extra,
            backend,
            (WIDTH, HEIGHT),
        ),
        "records introducing an unembedded gradient pipeline must not be reported as covered"
    );
    let mut other_backend = base.clone();
    other_backend[BACKEND] ^= 1;
    assert!(
        !cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &other_backend,
            &base,
            backend,
            (WIDTH, HEIGHT),
        ),
        "records from another backend must not cover this backend's first screen"
    );
}

fn sparkline_primitives(brush: Brush) -> Vec<DrawPrimitive> {
    let mut path = Path::new();
    let pts = [
        (4.0, 44.0),
        (16.0, 14.0),
        (30.0, 32.0),
        (46.0, 10.0),
        (58.0, 44.0),
    ];
    path.move_to(Point::new(pts[0].0, pts[0].1));
    for &(x, y) in &pts[1..] {
        path.line_to(Point::new(x, y));
    }
    path.close();
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(64.0, 50.0), &mut recording);
    let paths: &mut dyn DrawScope = &mut scope;
    paths.draw_path(&path, brush, DrawStyle::Fill);
    scope.into_primitives()
}

pub(crate) fn clip_tier_shapes(clip: Option<Rect>) -> Vec<RenderNode> {
    let solid_spark = sparkline_primitives(Brush::solid(Color(0.2, 0.7, 0.5, 1.0)));
    let grad_spark = sparkline_primitives(Brush::vertical_gradient(
        vec![Color(0.2, 0.6, 0.95, 0.9), Color(0.2, 0.6, 0.95, 0.15)],
        0.0,
        50.0,
    ));
    let stroke_box = DrawPrimitive::RoundRect {
        rect: rect(4.0, 4.0, 56.0, 42.0),
        brush: Brush::solid(Color(0.95, 0.8, 0.25, 1.0)),
        radii: CornerRadii::uniform(6.0),
        stroke: Some(Stroke {
            width: 2.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
        }),
    };
    let fill_box = DrawPrimitive::RoundRect {
        rect: rect(8.0, 8.0, 48.0, 34.0),
        brush: Brush::solid(Color(0.15, 0.25, 0.45, 1.0)),
        radii: CornerRadii::uniform(4.0),
        stroke: None,
    };
    let mut nodes = vec![
        support::draw_node(fill_box, clip),
        support::draw_node(stroke_box, clip),
    ];
    for primitive in solid_spark.into_iter().chain(grad_spark) {
        nodes.push(support::draw_node(primitive, clip));
    }
    nodes
}

pub(crate) fn rounded_clip_card_screen() -> LayerNode {
    let bounds = rect(0.0, 0.0, 64.0, 50.0);
    let rounded_card = crate::shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(8.0, 6.0),
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
            compositing_strategy: CompositingStrategy::Auto,
            ..GraphicsLayer::default()
        },
        clip_tier_shapes(None),
    );
    let unmasked_layer = crate::shared_test_support::layer_node(
        rect(0.0, 0.0, 48.0, 40.0),
        ProjectiveTransform::translation(96.0, 10.0),
        GraphicsLayer {
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            rect(0.0, 0.0, 48.0, 40.0),
            Color(0.3, 0.4, 0.8, 1.0),
        )],
    );
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), Color::BLACK),
            RenderNode::Layer(Box::new(rounded_card)),
            RenderNode::Layer(Box::new(unmasked_layer)),
        ],
    )
}

#[test]
fn first_screen_pipelines_covered_accepts_clip_supersets_on_webgl_only() {
    let Ok(mut rounded) = support::headless_renderer() else {
        return;
    };
    let mut tested_direct_renderer =
        support::LockedRenderer::beside_locked().expect("second renderer");
    let tested_direct = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), Color::BLACK),
            RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
                rect(0.0, 0.0, 64.0, 50.0),
                ProjectiveTransform::translation(8.0, 6.0),
                GraphicsLayer::default(),
                clip_tier_shapes(Some(rect(0.25, 0.25, 63.5, 49.5))),
            ))),
        ],
    );
    support::capture_graph(&mut rounded, &rounded_clip_card_screen(), WIDTH, HEIGHT);
    support::capture_graph(&mut tested_direct_renderer, &tested_direct, WIDTH, HEIGHT);
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real FIRST_SCREEN_ENDED window"
    )]
    std::thread::sleep(FIRST_SCREEN_ENDED);
    let rounded_bytes = rounded
        .first_screen_pipelines()
        .expect("rounded first screen ended");
    let direct_bytes = tested_direct_renderer
        .first_screen_pipelines()
        .expect("direct tested screen ended");
    drop(tested_direct_renderer);
    drop(rounded);

    let retag = |bytes: &[u8], backend: wgpu::Backend| {
        let mut copy = bytes.to_vec();
        copy[BACKEND] = backend as u8;
        copy
    };
    let rounded_gl = retag(&rounded_bytes, wgpu::Backend::Gl);
    let direct_gl = retag(&direct_bytes, wgpu::Backend::Gl);
    let rounded_vk = retag(&rounded_bytes, wgpu::Backend::Vulkan);
    let direct_vk = retag(&direct_bytes, wgpu::Backend::Vulkan);
    assert!(
        cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &rounded_gl,
            &direct_gl,
            wgpu::Backend::Gl,
            (WIDTH, HEIGHT),
        ),
        "WebGL2 Rounded first-screen shapes must cover Tested shapes via clip-superset reuse"
    );
    assert!(
        !cranpose_render_wgpu::WgpuRenderer::first_screen_pipelines_covered(
            &rounded_vk,
            &direct_vk,
            wgpu::Backend::Vulkan,
            (WIDTH, HEIGHT),
        ),
        "Vulkan must not treat Rounded first-screen shapes as covering Tested shapes"
    );
}
