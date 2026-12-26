// Path fills that share draws, chunks and stored tables with other shapes show
// the same pixels however the renderer lays them out: from the sides between
// their slices, slice by slice while one pipeline of a page stands in for
// theirs, in a chunk of the frame, in tables of their own or in a chunk that
// full repaints replay, on storage buffers and on the uniform blocks of WebGL.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{
    MutableState, NodeId, debug_toggles::set_debug_toggle, location_key, rememberMutableStateOf,
};
use cranpose_render_common::graph::{
    DrawCommandId, DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
};
use cranpose_render_wgpu::{CompileHoldGuard, WgpuRenderer};
use cranpose_ui::{composable, widgets::Canvas};
use cranpose_ui_graphics::{
    Brush, Color, CommandRecording, DrawPlacement, DrawScope, DrawScopeDefault, DrawStyle,
    GraphicsLayer, LayerShape, Path, Point, Rect, RoundedCornerShape, Size, TileMode,
};

use crate::support::{
    self, LockedRenderer,
    ablated::{ABLATE, FRAME, capture_without, layer, page, rect, turned_under},
};

const SIDE: f32 = FRAME as f32;
const RED: Color = Color(0.85, 0.15, 0.2, 1.0);
const INK: Color = Color(0.1, 0.3, 0.8, 0.55);
const LEAF: Color = Color(0.2, 0.7, 0.3, 0.7);

fn run(command: Option<NodeId>, draw: impl FnOnce(&mut dyn DrawScope)) -> RenderNode {
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(SIDE, SIDE), &mut recording);
    draw(&mut scope);
    RenderNode::DrawRun(DrawRunNode::for_command(
        PrimitivePhase::BeforeChildren,
        command.map(|node_id| DrawCommandId {
            node_id,
            command_index: 0,
            placement: DrawPlacement::Behind,
        }),
        scope.into_primitives(),
    ))
}

// A closed area of `steps` slices under a curve in `area`, whose sides stand
// between the pixels' edges.
fn wave(area: Rect, steps: u16) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(area.x + 0.5, area.y + area.height));
    for step in 0..=steps {
        let along = f32::from(step) / f32::from(steps);
        let height = area.height * (0.55 + 0.4 * (along * 11.0 + area.x).sin());
        path.line_to(Point::new(
            area.x + 0.5 + along * area.width,
            area.y + area.height - height,
        ));
    }
    path.line_to(Point::new(area.x + 0.5 + area.width, area.y + area.height));
    path.close();
    path
}

// A triangle on `at` with a hole, so two slices lie one over the other.
fn holed(at: Point, size: f32) -> Path {
    let mut path = Path::new();
    for corners in [
        [(0.0, 1.0), (0.5, 0.0), (1.0, 0.9)],
        [(0.35, 0.75), (0.7, 0.7), (0.5, 0.35)],
    ] {
        for (index, (x, y)) in corners.into_iter().enumerate() {
            let corner = Point::new(at.x + x * size, at.y + y * size);
            if index == 0 {
                path.move_to(corner);
            } else {
                path.line_to(corner);
            }
        }
        path.close();
    }
    path
}

fn ramp(top: f32, bottom: f32) -> Brush {
    Brush::vertical_gradient(vec![RED.with_alpha(0.9), LEAF.with_alpha(0.2)], top, bottom)
}

fn stops(top: f32, bottom: f32) -> Brush {
    Brush::vertical_gradient_stops(
        vec![(0.0, INK), (0.3, RED.with_alpha(0.8)), (1.0, LEAF)],
        top,
        bottom,
        TileMode::Clamp,
    )
}

fn fill(scope: &mut dyn DrawScope, path: &Path, brush: Brush) {
    scope.draw_path(path, brush, DrawStyle::Fill);
}

// Runs of a few shapes each. Paths of one look lie apart, with shapes of other
// kinds between them that share no pixel with the later ones.
fn runs_of_a_few() -> Vec<RenderNode> {
    let single = |path: Path, brush: Brush| run(None, move |scope| fill(scope, &path, brush));
    vec![
        single(wave(rect(4.0, 4.0, 60.0, 40.0), 23), Brush::solid(INK)),
        // Over a part of the first one, and it starts in the middle of a pixel.
        single(holed(Point::new(20.25, 10.5), 38.0), Brush::solid(LEAF)),
        single(wave(rect(70.0, 4.0, 60.0, 40.0), 17), ramp(4.0, 44.0)),
        run(None, |scope| {
            scope.draw_rect_at(rect(140.0, 6.0, 40.0, 30.0), Brush::solid(RED));
        }),
        single(wave(rect(136.0, 40.0, 56.0, 20.0), 9), Brush::solid(LEAF)),
        single(wave(rect(4.0, 50.0, 60.0, 30.0), 11), stops(50.0, 80.0)),
        single(wave(rect(70.0, 50.0, 50.0, 30.0), 31), ramp(50.0, 80.0)),
        // A path on an opaque card. The three after it join a draw below the
        // card.
        run(None, |scope| {
            scope.draw_rect_at(rect(124.0, 64.0, 50.0, 42.0), Brush::solid(RED));
        }),
        single(wave(rect(128.0, 66.0, 42.0, 38.0), 7), ramp(66.0, 104.0)),
        single(holed(Point::new(178.0, 64.0), 10.0), Brush::solid(INK)),
        single(holed(Point::new(178.0, 78.0), 10.0), Brush::solid(LEAF)),
        single(holed(Point::new(178.0, 92.0), 10.0), Brush::solid(INK)),
        single(holed(Point::new(150.5, 8.0), 24.0), Brush::solid(INK)),
    ]
}

fn placed_paths() -> Vec<RenderNode> {
    let pair = |at: Point| {
        run(None, move |scope| {
            let area = rect(at.x, at.y, 44.0, 26.0);
            fill(scope, &wave(area, 13), Brush::solid(INK));
            fill(scope, &holed(at, 25.0), ramp(at.y, at.y + 25.0));
        })
    };
    let rounded = GraphicsLayer {
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(70.0)),
        ..GraphicsLayer::default()
    };
    vec![
        turned_under(24.0, vec![pair(Point::new(40.0, 96.0))]),
        layer(
            rounded,
            ProjectiveTransform::identity(),
            vec![pair(Point::new(2.0, 170.0))],
        ),
        pair(Point::new(70.25, 90.5)),
    ]
}

// One run of rects and paths that fills tables of its own, `step` of the
// changes on. It begins with the background of the page.
fn long_run(command: Option<NodeId>, step: u16) -> RenderNode {
    run(command, |scope| {
        scope.draw_rect(Brush::solid(Color::WHITE));
        for bar in 0..40u16 {
            let at = rect(100.0 + f32::from(bar) * 2.0, 110.0, 1.0, 12.0);
            scope.draw_rect_at(at, Brush::solid(INK));
        }
        fill(
            scope,
            &wave(rect(100.0, 124.0, 80.0, 24.0), 40 + step * 7),
            Brush::solid(LEAF),
        );
        fill(
            scope,
            &holed(Point::new(110.0 + f32::from(step), 120.0), 30.0),
            Brush::solid(if step == 2 { RED } else { INK }),
        );
        scope.draw_rect_at(rect(150.0, 150.0, 20.0, 8.0), Brush::solid(RED));
        fill(
            scope,
            &wave(rect(100.0, 160.0, 80.0, 24.0), 29),
            ramp(160.0, 184.0),
        );
    })
}

// More paths of a colour each than a uniform block holds rows.
fn many_paths() -> RenderNode {
    run(None, |scope| {
        for index in 0..300u16 {
            let at = Point::new(
                4.0 + f32::from(index % 30) * 3.1,
                128.0 + f32::from(index / 30) * 3.3,
            );
            let hue = f32::from(index) / 300.0;
            let brush = if index.is_multiple_of(7) {
                ramp(at.y, at.y + 3.0)
            } else {
                Brush::solid(Color(hue, 1.0 - hue, 0.4, 0.8))
            };
            fill(scope, &holed(at, 3.0), brush);
        }
    })
}

fn whole_page(command: Option<NodeId>, step: u16) -> LayerNode {
    let mut children = vec![long_run(command, step)];
    children.extend(runs_of_a_few());
    children.extend(placed_paths());
    children.push(many_paths());
    page(children)
}

fn device_limits() -> [wgpu::Limits; 2] {
    [
        wgpu::Limits::default(),
        wgpu::Limits::downlevel_webgl2_defaults(),
    ]
}

fn settled(renderer: &mut LockedRenderer, graph: &LayerNode) -> Vec<u8> {
    support::capture_graph_settled(renderer, graph, FRAME, FRAME).pixels
}

#[test]
fn paths_that_join_older_draws_show_the_same_pixels() {
    for limits in device_limits() {
        for scale in [1.0, 1.37] {
            let graph = whole_page(None, 0);
            let Some(pairs) = capture_without("grouped_draws", limits.clone(), scale, &graph)
            else {
                return;
            };
            for pair in &pairs {
                pair.assert_same_pixels();
                assert!(
                    pair.whole.stats.draw_calls < pair.without.stats.draw_calls,
                    "paths of one look join: {} draws, {} without the grouping",
                    pair.whole.stats.draw_calls,
                    pair.without.stats.draw_calls
                );
            }
        }
    }
}

// A frame that repaints the page draws the long run from tables that hold it
// alone once it stays as it is for some frames. A change of its paths then
// writes the tables anew.
#[test]
fn a_run_with_paths_in_tables_of_its_own_draws_as_it_does_in_a_frame_s_chunk() {
    let mut kept = support::headless_renderer().expect("GPU required");
    let mut fresh = LockedRenderer::beside_locked().expect("a second renderer");
    for step in [0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 0, 0, 0] {
        let stored = settled(&mut kept, &whole_page(Some(NodeId(7)), step));
        let chunk = settled(&mut fresh, &whole_page(None, step));
        support::assert_same_bytes("a stored run with paths", FRAME, &stored, &chunk);
    }
    drop(fresh);
    drop(kept);
}

// Triangles that stand in for a pipeline read the tables of a chunk in the
// order of its draws.
#[test]
fn paths_that_join_older_draws_wait_for_their_pipelines_as_the_same_triangles() {
    let graph = whole_page(None, 0);
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::prime_mesh_fallback(&mut renderer, FRAME);
    let hold = CompileHoldGuard::install();
    let mut captured = |part| {
        set_debug_toggle(ABLATE, part);
        let pixels = support::capture_graph(&mut renderer, &graph, FRAME, FRAME).pixels;
        set_debug_toggle(ABLATE, None);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        assert!(!stats.pipelines_settled(), "triangles stand in");
        pixels
    };
    let (joined, apart) = (captured(None), captured(Some("grouped_draws")));
    drop(hold);
    drop(renderer);
    support::assert_same_bytes("paths as triangles", FRAME, &joined, &apart);
}

// A page starts with one pipeline that draws every kind of shape. It draws
// the paths, those of a long run too, until the browser has compiled theirs.
#[test]
fn a_page_shows_its_paths_alike_before_and_after_their_pipelines_land() {
    let graph = whole_page(Some(NodeId(7)), 0);
    let mut browser = support::browser_renderer().expect("GPU required");
    let first = support::capture_graph(&mut browser, &graph, FRAME, FRAME).pixels;
    for _ in 0..3 {
        let next = support::capture_graph(&mut browser, &graph, FRAME, FRAME).pixels;
        support::assert_same_bytes("a frame of stand-ins", FRAME, &first, &next);
    }
    let stand_ins = browser.last_frame_stats().expect("frame statistics");
    assert!(stand_ins.shape_pipeline_fallback_draws > 0);
    browser.compile_pipelines_in_background();
    let landed = settled(&mut browser, &graph);
    let own = browser.last_frame_stats().expect("frame statistics");
    drop(browser);
    assert_eq!(own.shape_pipeline_fallback_draws, 0);
    assert!(
        own.upload_bytes < stand_ins.upload_bytes,
        "a path takes less than its slices: {} bytes and {} before",
        own.upload_bytes,
        stand_ins.upload_bytes
    );
    support::assert_bytes_within("the landed pipelines", FRAME, &first, &landed, 1);
}

// Small paths on a canvas, whose slices change with `version`.
#[composable]
fn Mark(index: u16, version: u16) {
    let (column, row) = (index % 12, index / 12);
    let place = [f32::from(column) * 21.0, f32::from(row) * 42.0, 20.0, 40.0];
    Canvas(support::rect_modifier(place), move |scope| {
        let steps = 3 + index % 5 + version * 4;
        fill(
            scope,
            &wave(rect(0.5, 1.0, 18.0, 20.0), steps),
            Brush::solid(if index.is_multiple_of(2) { INK } else { LEAF }),
        );
        if index.is_multiple_of(5) {
            scope.draw_rect_at(rect(2.0, 24.0, 5.0, 5.0), Brush::solid(RED));
        }
        if index.is_multiple_of(4) {
            let at = Point::new(f32::from(version) + 4.25, 22.0);
            fill(scope, &holed(at, 14.0), ramp(22.0, 36.0));
        }
    });
}

// A third of the marks change from each step to the next.
#[composable]
fn Marks(step: MutableState<u16>) {
    support::FramePage(FRAME, FRAME, Color::WHITE, move || {
        let step = step.get();
        for index in 0..72 {
            Mark(index, (step + index % 3) / 3);
        }
    });
}

fn marks_shell(renderer: WgpuRenderer, first: u16) -> (AppShell<WgpuRenderer>, MutableState<u16>) {
    let states = Rc::new(Cell::new(None));
    let of_page = Rc::clone(&states);
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let step = rememberMutableStateOf(move || first);
            of_page.set(Some(step));
            Marks(step);
        },
        (FRAME, FRAME),
        (SIDE, SIDE),
        1.0,
    );
    shell.update();
    (shell, states.get().expect("the page ran"))
}

// Canvases of paths that change beside others that stay: each frame shows what
// a page that starts there shows.
#[test]
fn paths_that_stay_while_others_change_keep_their_pixels() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("GPU required");
    let (mut kept, step) = marks_shell(renderer, 0);
    for at in 1..=12 {
        kept.debug_enter_app_context(|| step.set(at));
        let (_, frame) = support::update_and_capture(&mut kept, FRAME, FRAME);
        let renderer = support::headless_renderer_beside_locked().expect("a second renderer");
        let (mut anew, _) = marks_shell(renderer, at);
        let (_, expected) = support::update_and_capture(&mut anew, FRAME, FRAME);
        support::assert_same_bytes(
            "paths beside changed ones",
            FRAME,
            &frame.pixels,
            &expected.pixels,
        );
    }
}
