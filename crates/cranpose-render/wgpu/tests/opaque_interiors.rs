//! A pass without composites lays the interiors of its opaque fills down
//! front to back in a depth pre-pass, so the fills later records hide are
//! never shaded. The pre-pass must change no pixel: every scene here draws
//! the same with it and without it.

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{
        DrawCommandId, DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode,
    },
};
use cranpose_render_wgpu::pipelines_created;
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPlacement, DrawPrimitive, DrawScope, DrawScopeDefault,
    GraphicsLayer, LayerShape, Point, Rect, RoundedCornerShape, Size, Stroke, StrokeCap,
    StrokeJoin, TileMode,
};

use crate::{shared_test_support, support, support::round_rect_fill as fill};

const FRAME: u32 = 200;
const NO_INTERIORS_FIRST: &str = "CRANPOSE_NO_INTERIORS_FIRST";

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn layer(alpha: f32, children: Vec<RenderNode>) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha,
            ..GraphicsLayer::default()
        },
        children,
    )))
}

fn frame_of(children: Vec<RenderNode>) -> LayerNode {
    let mut nodes = vec![fill(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        Color::from_rgb_u8(20, 24, 40),
        0.0,
        None,
    )];
    nodes.extend(children);
    shared_test_support::layer_node(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

/// Levels nested like replies in a thread, each inset from the last, with
/// a translucent veil and a stroked frame across them.
fn nested_levels() -> Vec<RenderNode> {
    let palette = [
        Color::from_rgb_u8(230, 80, 60),
        Color::from_rgb_u8(60, 170, 90),
        Color::from_rgb_u8(70, 110, 230),
    ];
    let mut nodes: Vec<RenderNode> = (0..24)
        .map(|level| {
            let inset = 3.0 * level as f32 + 0.25;
            fill(
                rect(
                    inset,
                    inset * 1.5,
                    FRAME as f32 - 2.0 * inset,
                    160.0 - inset,
                ),
                palette[level % palette.len()],
                4.0,
                None,
            )
        })
        .collect();
    nodes.push(fill(
        rect(30.5, 40.0, 120.0, 90.0),
        Color(0.9, 0.9, 0.2, 0.5),
        12.0,
        None,
    ));
    nodes.push(support::draw_node(
        DrawPrimitive::Rect {
            rect: rect(20.0, 20.0, 160.0, 160.0),
            brush: Brush::solid(Color::WHITE),
            stroke: Some(Stroke {
                width: 3.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
            }),
        },
        None,
    ));
    nodes
}

/// A captured frame and the interior draws it made.
struct Capture {
    pixels: Vec<u8>,
    interior_draws: u32,
    depth_passes: u32,
    /// Every draw took the pipeline it asked for.
    settled: bool,
}

/// Captures `graph` with the pre-pass and then without it.
fn capture_both_ways(graph: impl Fn() -> LayerNode) -> Option<(Capture, Capture)> {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping opaque interiors: {err}");
            return None;
        }
    };
    let capture = |renderer: &mut support::LockedRenderer| {
        renderer.scene_mut().describe(&graph());
        let frame = renderer
            .capture_frame(FRAME, FRAME)
            .expect("capture should succeed");
        let stats = renderer.last_frame_stats().expect("stats");
        Capture {
            pixels: frame.pixels,
            interior_draws: stats.shape_interior_draws,
            depth_passes: stats.depth_passes,
            settled: stats.pipelines_settled(),
        }
    };
    let first = capture(&mut renderer);
    cranpose_core::debug_toggles::set_debug_toggle(NO_INTERIORS_FIRST, Some("1"));
    let without = capture(&mut renderer);
    cranpose_core::debug_toggles::set_debug_toggle(NO_INTERIORS_FIRST, None);
    Some((first, without))
}

fn assert_same_pixels(with: &[u8], without: &[u8]) {
    let differing = support::differing_pixels(FRAME, with, without);
    assert!(
        differing.is_empty(),
        "the pre-pass changed pixels: {}",
        support::describe_differing(&differing)
    );
}

#[test]
fn nested_opaque_fills_draw_the_same_pixels_with_their_interiors_laid_down_first() {
    let Some((with, without)) = capture_both_ways(|| frame_of(nested_levels())) else {
        return;
    };
    assert!(
        with.interior_draws > 0,
        "the nested fills lay interiors down first"
    );
    assert_eq!(
        without.interior_draws, 0,
        "turned off, no pass lays interiors down"
    );
    assert_same_pixels(&with.pixels, &without.pixels);
}

/// What `renderer` draws of the nested levels, and its statistics.
fn capture_levels(renderer: &mut support::LockedRenderer) -> Capture {
    renderer.scene_mut().describe(&frame_of(nested_levels()));
    let frame = renderer
        .capture_frame(FRAME, FRAME)
        .expect("capture should succeed");
    let stats = renderer.last_frame_stats().expect("stats");
    Capture {
        pixels: frame.pixels,
        interior_draws: stats.shape_interior_draws,
        depth_passes: stats.depth_passes,
        settled: stats.pipelines_settled(),
    }
}

#[test]
fn a_renderer_compiling_in_the_background_lays_interiors_down_once_their_pipelines_land() {
    let expected = {
        let Ok(mut inline) = support::headless_renderer() else {
            return;
        };
        capture_levels(&mut inline)
    };
    let Ok(mut renderer) = support::headless_renderer_compiling_in_background() else {
        return;
    };
    let first = capture_levels(&mut renderer);
    assert_eq!(
        first.depth_passes, 0,
        "the first frame draws without the pre-pass while its pipelines build"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let landed = loop {
        let frame = capture_levels(&mut renderer);
        if frame.depth_passes > 0 && frame.settled {
            break frame;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the pre-pass's pipelines never landed"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(
        landed.interior_draws > 0,
        "once they land, the nested fills lay interiors down first"
    );
    assert_same_pixels(&expected.pixels, &landed.pixels);
}

#[test]
fn a_clipped_opaque_fill_hides_only_what_its_clip_shows() {
    let red = Color::from_rgb_u8(220, 40, 40);
    let green = Color::from_rgb_u8(40, 200, 90);
    let graph = || {
        frame_of(vec![
            fill(rect(20.0, 20.0, 160.0, 160.0), red, 0.0, None),
            fill(
                rect(20.0, 20.0, 160.0, 160.0),
                green,
                0.0,
                Some(rect(20.0, 20.0, 80.0, 160.0)),
            ),
        ])
    };
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert!(with.interior_draws > 0);
    assert_same_pixels(&with.pixels, &without.pixels);
    let pixel = |x: usize, y: usize| {
        let at = (y * FRAME as usize + x) * 4;
        with.pixels[at..at + 3].to_vec()
    };
    assert_eq!(
        pixel(60, 100),
        vec![40, 200, 90],
        "the clip shows the green"
    );
    assert_eq!(
        pixel(140, 100),
        vec![220, 40, 40],
        "past the clip the red shows"
    );
}

// A rounded clip cut by a rect clip above it, as a card a list scrolls
// part way under a header: its fill's interior stays within the cut.
#[test]
fn a_rounded_clip_cut_by_a_clip_above_lays_no_interior_past_the_cut() {
    let amber = Color::from_rgb_u8(230, 170, 40);
    let green = Color::from_rgb_u8(40, 200, 90);
    let clipped = |bounds: Rect, at: Point, shape: LayerShape, children: Vec<RenderNode>| {
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            bounds,
            ProjectiveTransform::translation(at.x, at.y),
            GraphicsLayer {
                clip: true,
                shape,
                ..GraphicsLayer::default()
            },
            children,
        )))
    };
    let graph = || {
        let card = clipped(
            rect(0.0, 0.0, 160.0, 100.0),
            Point { x: 20.0, y: -40.0 },
            LayerShape::Rounded(RoundedCornerShape::uniform(12.0)),
            vec![fill(rect(0.0, 0.0, 160.0, 100.0), green, 0.0, None)],
        );
        frame_of(vec![
            fill(rect(0.0, 0.0, 200.0, 60.0), amber, 0.0, None),
            clipped(
                rect(0.0, 0.0, 200.0, 140.0),
                Point { x: 0.0, y: 60.0 },
                LayerShape::Rectangle,
                vec![card],
            ),
        ])
    };
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert_same_pixels(&with.pixels, &without.pixels);
    let pixel = |x: usize, y: usize| {
        let at = (y * FRAME as usize + x) * 4;
        with.pixels[at..at + 3].to_vec()
    };
    assert_eq!(
        pixel(100, 40),
        vec![230, 170, 40],
        "above the cut the strip shows"
    );
    assert_eq!(pixel(100, 80), vec![40, 200, 90], "below it the card shows");
}

#[test]
fn a_fill_under_layer_alpha_hides_nothing_beneath_it() {
    let graph = || {
        frame_of(vec![
            fill(
                rect(20.0, 20.0, 160.0, 160.0),
                Color::from_rgb_u8(220, 40, 40),
                8.0,
                None,
            ),
            layer(
                0.5,
                vec![fill(
                    rect(40.0, 40.0, 120.0, 120.0),
                    Color::from_rgb_u8(40, 200, 90),
                    8.0,
                    None,
                )],
            ),
        ])
    };
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert_same_pixels(&with.pixels, &without.pixels);
    let at = (100 * FRAME as usize + 100) * 4;
    assert!(
        with.pixels[at] > 100 && with.pixels[at + 1] > 100,
        "the red shows through the half-transparent green: {:?}",
        &with.pixels[at..at + 4]
    );
}

/// A half-transparent layer turned by `degrees` (a projective composite
/// when turned, a blit when not) between two opaque fills, translucent
/// within, so only the pass compositing it can take a depth buffer.
fn layer_between_opaque_fills(degrees: f32) -> LayerNode {
    let frame = rect(0.0, 0.0, FRAME as f32, FRAME as f32);
    frame_of(vec![
        fill(
            rect(10.0, 10.0, 120.0, 120.0),
            Color::from_rgb_u8(220, 40, 40),
            6.0,
            None,
        ),
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            frame,
            support::turned_about_centre(frame, degrees),
            GraphicsLayer {
                alpha: 0.5,
                ..GraphicsLayer::default()
            },
            vec![fill(
                rect(40.0, 40.0, 120.0, 120.0),
                Color(0.2, 0.8, 0.4, 0.8),
                8.0,
                None,
            )],
        ))),
        fill(
            rect(100.0, 100.0, 90.0, 90.0),
            Color::from_rgb_u8(40, 80, 220),
            6.0,
            None,
        ),
    ])
}

#[test]
fn a_layer_turned_between_opaque_fills_takes_its_place_in_the_pre_pass() {
    let Some((with, without)) = capture_both_ways(|| layer_between_opaque_fills(7.0)) else {
        return;
    };
    assert!(
        with.depth_passes == 1 && with.interior_draws > 0,
        "the pass that composites the turned layer lays its opaque interiors down first: {} depth passes",
        with.depth_passes
    );
    assert_same_pixels(&with.pixels, &without.pixels);
}

#[test]
fn a_layer_composited_between_opaque_fills_takes_its_place_in_the_pre_pass() {
    let Some((with, without)) = capture_both_ways(|| layer_between_opaque_fills(0.0)) else {
        return;
    };
    assert!(
        with.depth_passes == 1 && with.interior_draws > 0,
        "the pass that composites the layer lays its opaque interiors down first: {} depth passes",
        with.depth_passes
    );
    assert_same_pixels(&with.pixels, &without.pixels);
    let pixel = |x: usize, y: usize| {
        let at = (y * FRAME as usize + x) * 4;
        with.pixels[at..at + 3].to_vec()
    };
    assert_eq!(
        pixel(150, 150),
        vec![40, 80, 220],
        "the later opaque fill hides the composite"
    );
    let over_red = pixel(60, 60);
    assert!(
        over_red[0] > 100 && over_red[1] > 100,
        "the composite blends over the earlier fill: {over_red:?}"
    );
}

#[test]
fn a_pass_of_small_shapes_alone_lays_no_interiors_down() {
    let graph = || {
        let dots = (0..40)
            .map(|index| {
                let x = (index % 8) as f32 * 24.0 + 4.0;
                let y = (index / 8) as f32 * 24.0 + 4.0;
                fill(
                    rect(x, y, 16.0, 16.0),
                    Color::from_rgb_u8(240, 200, 80),
                    8.0,
                    None,
                )
            })
            .collect();
        shared_test_support::layer_node(
            rect(0.0, 0.0, FRAME as f32, FRAME as f32),
            ProjectiveTransform::identity(),
            GraphicsLayer::default(),
            dots,
        )
    };
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert_eq!(
        with.interior_draws, 0,
        "a small circle's inset square is under the least an occluder takes"
    );
    assert_same_pixels(&with.pixels, &without.pixels);
}

#[test]
fn opaque_circles_lay_their_inset_squares_down_and_draw_the_same_pixels() {
    // Stripes beneath show through any pixel of a circle's inset square
    // that its fill does not cover whole: laying the square down first
    // would hide them there.
    let graph = || {
        let stripes = (0..10u8).map(|band| {
            fill(
                rect(0.0, f32::from(band) * 20.0, FRAME as f32, 10.0),
                Color::from_rgb_u8(200, 60 + band * 15, 90),
                0.0,
                None,
            )
        });
        let circles = [50.0f32, 63.3, 80.7, 97.1, 120.0]
            .into_iter()
            .enumerate()
            .map(|(index, diameter)| {
                let offset = index as f32 * 13.37;
                fill(
                    rect(
                        offset % 80.0 + 0.3,
                        (offset * 1.7) % 80.0 + 0.6,
                        diameter,
                        diameter,
                    ),
                    Color::from_rgb_u8(40, 180, 220),
                    diameter / 2.0,
                    None,
                )
            });
        frame_of(stripes.chain(circles).collect())
    };
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert!(
        with.interior_draws > 0,
        "the circles lay their inset squares down first"
    );
    assert_same_pixels(&with.pixels, &without.pixels);
}

/// Levels nested like replies in a thread, each turned a little against the
/// one around it, so every level draws in place under a transform.
fn turned_levels(level: usize) -> RenderNode {
    let palette = [
        Color::from_rgb_u8(230, 80, 60),
        Color::from_rgb_u8(60, 170, 90),
        Color::from_rgb_u8(70, 110, 230),
    ];
    let frame = rect(0.0, 0.0, FRAME as f32, FRAME as f32);
    let inset = 5.0 * level as f32 + 10.25;
    let mut children = vec![fill(
        rect(
            inset,
            inset,
            FRAME as f32 - 2.0 * inset,
            FRAME as f32 - 2.0 * inset,
        ),
        palette[level % palette.len()],
        4.0,
        None,
    )];
    if level < 12 {
        children.push(turned_levels(level + 1));
    }
    let degrees = if level.is_multiple_of(2) { 2.5 } else { -1.5 };
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        frame,
        support::turned_about_centre(frame, degrees),
        GraphicsLayer::default(),
        children,
    )))
}

#[test]
fn turned_opaque_fills_lay_their_interiors_down_and_draw_the_same_pixels() {
    let alone = || {
        shared_test_support::layer_node(
            rect(0.0, 0.0, FRAME as f32, FRAME as f32),
            ProjectiveTransform::identity(),
            GraphicsLayer::default(),
            vec![turned_levels(0)],
        )
    };
    let Some((alone, _)) = capture_both_ways(alone) else {
        return;
    };
    assert_eq!(
        alone.interior_draws, 1,
        "the turned levels lay their interiors down, in the one draw they share"
    );
    let Some((with, without)) = capture_both_ways(|| frame_of(vec![turned_levels(0)])) else {
        return;
    };
    assert_eq!(
        with.interior_draws, 2,
        "the flat page and the turned levels, turned but once, keep their own pipelines"
    );
    assert_eq!(without.interior_draws, 0);
    assert_same_pixels(&with.pixels, &without.pixels);
}

fn turned_cell(area: Rect, color: Color) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        support::turned_about_centre(area, 3.0),
        GraphicsLayer::default(),
        vec![fill(area, color, 3.0, None)],
    )))
}

#[test]
fn a_turned_fill_too_small_to_hide_others_builds_no_pipeline_for_an_interior() {
    let Ok(mut renderer) = support::headless_renderer() else {
        return;
    };
    let mut capture = |children: Vec<RenderNode>| {
        let built = pipelines_created();
        renderer.scene_mut().describe(&frame_of(children));
        renderer
            .capture_frame(FRAME, FRAME)
            .expect("capture should succeed");
        let stats = renderer.last_frame_stats().expect("stats");
        (pipelines_created() - built, stats.shape_interior_draws)
    };
    let (_, page_interiors) = capture(Vec::new());
    let (built, interiors) = capture(vec![turned_cell(
        cell_area(0),
        Color::from_rgb_u8(60, 170, 90),
    )]);
    assert_eq!(
        (page_interiors, interiors),
        (1, 1),
        "the page alone lays an interior down"
    );
    assert!(
        built <= 1,
        "the turned cell needs the pipeline that paints it, not {built}"
    );
}

/// Cells in rows, every other one turned a little in place, or only the
/// flat ones when `turned` is false: enough changes between flat and turned
/// for the pass to draw both with the pipeline telling them apart.
fn alternating_cells(turned: bool) -> LayerNode {
    let palette = [
        Color::from_rgb_u8(230, 80, 60),
        Color::from_rgb_u8(60, 170, 90),
    ];
    let cells = (0..CELLS)
        .filter(|index| turned || index % 2 == 0)
        .map(|index| {
            let area = cell_area(index);
            if index % 2 == 0 {
                fill(area, palette[0], 3.0, None)
            } else {
                turned_cell(area, palette[1])
            }
        })
        .collect();
    frame_of(cells)
}

const CELLS: usize = 16;

fn cell_area(index: usize) -> Rect {
    rect(
        10.25 + 24.0 * (index % 8) as f32,
        40.5 + 32.0 * (index / 8) as f32,
        16.0,
        16.0,
    )
}

#[test]
fn turned_cells_among_flat_ones_add_no_draws_and_leave_the_flat_pixels_alone() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping mixed turns: {err}");
            return;
        }
    };
    let mut capture = |turned: bool| {
        renderer.scene_mut().describe(&alternating_cells(turned));
        let frame = renderer
            .capture_frame(FRAME, FRAME)
            .expect("capture should succeed");
        let stats = renderer.last_frame_stats().expect("stats");
        (frame.pixels, stats.draw_calls)
    };
    let (mixed, mixed_draws) = capture(true);
    let (flat, flat_draws) = capture(false);
    assert_eq!(
        mixed_draws, flat_draws,
        "turned records share the flat ones' pipeline, so interleaving them splits no draw"
    );
    let row = FRAME as usize * 4;
    for index in (0..CELLS).step_by(2) {
        let area = cell_area(index);
        let left = area.x as usize - 1;
        let top = area.y as usize - 1;
        for y in top..top + 20 {
            let span = y * row + left * 4..y * row + (left + 19) * 4;
            assert_eq!(
                mixed[span.clone()],
                flat[span],
                "flat cell {index} draws as it does alone, at row {y}"
            );
        }
    }
}

fn cleared_page(draw: impl Fn(&mut DrawScopeDefault, f32)) -> LayerNode {
    let size = FRAME as f32;
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(size, size), &mut recording);
    scope.draw_rect(Brush::solid(Color::from_rgb_u8(20, 24, 40)));
    draw(&mut scope, size);
    shared_test_support::layer_node(
        rect(0.0, 0.0, size, size),
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        vec![RenderNode::DrawRun(DrawRunNode::for_command(
            PrimitivePhase::BeforeChildren,
            Some(DrawCommandId {
                node_id: NodeId(7_500),
                command_index: 0,
                placement: DrawPlacement::Behind,
            }),
            scope.into_primitives(),
        ))],
    )
}

fn assert_cleared_without_depth(graph: impl Fn() -> LayerNode) {
    let Some((with, without)) = capture_both_ways(graph) else {
        return;
    };
    assert_eq!(
        with.depth_passes, 0,
        "the background is the pass's clear, so nothing is left to lay down"
    );
    assert_same_pixels(&with.pixels, &without.pixels);
}

#[test]
fn a_background_the_pass_clears_to_leaves_the_pass_without_a_depth_buffer() {
    assert_cleared_without_depth(|| {
        cleared_page(|scope, size| {
            scope.draw_circle(
                Brush::radial_gradient_tiled(
                    vec![Color(1.0, 0.8, 0.3, 0.9), Color(0.2, 0.4, 1.0, 0.0)],
                    Point::new(60.0, 60.0),
                    60.0,
                    TileMode::Clamp,
                ),
                Point::new(size * 0.5, size * 0.5),
                60.0,
            );
        })
    });
}

#[test]
fn a_cleared_background_sharing_its_segment_with_translucent_fills_takes_no_depth_buffer() {
    assert_cleared_without_depth(|| {
        cleared_page(|scope, size| {
            scope.draw_rect_at(
                rect(size * 0.25, size * 0.25, size * 0.5, size * 0.5),
                Brush::solid(Color(0.9, 0.5, 0.2, 0.6)),
            );
        })
    });
}

#[test]
fn an_opaque_card_after_a_cleared_background_in_its_segment_still_lays_its_interior_down() {
    let Some((with, without)) = capture_both_ways(|| {
        cleared_page(|scope, size| {
            scope.draw_rect_at(
                rect(size * 0.1, size * 0.1, size * 0.3, size * 0.3),
                Brush::solid(Color(0.9, 0.5, 0.2, 0.6)),
            );
            scope.draw_round_rect_at(
                rect(size * 0.2, size * 0.2, size * 0.6, size * 0.6),
                Brush::solid(Color::from_rgb_u8(200, 210, 230)),
                CornerRadii::uniform(12.0),
            );
        })
    }) else {
        return;
    };
    assert_eq!(with.depth_passes, 1, "the card occludes what it covers");
    assert!(with.interior_draws > 0);
    assert_same_pixels(&with.pixels, &without.pixels);
}

#[test]
fn a_pass_of_more_fills_than_the_depth_buffer_has_levels_draws_them_all() {
    // Sixteen bits tell 65,535 levels apart, and a fill past them would lie
    // outside the depth range.
    for (fills, depth_passes) in [(65_000u32, 1), (66_000, 0)] {
        let Some((with, without)) = capture_both_ways(|| {
            cleared_page(|scope, size| {
                scope.draw_rect_at(
                    rect(0.0, 0.0, size, size * 0.5),
                    Brush::solid(Color::from_rgb_u8(40, 90, 160)),
                );
                for fill in 0..fills {
                    let (column, row) = (fill % 50, fill / 50 % 50);
                    scope.draw_rect_at(
                        rect(column as f32 * 4.0, row as f32 * 4.0, 3.0, 3.0),
                        Brush::solid(Color::from_rgb_u8(200, (fill % 251) as u8, 60)),
                    );
                }
                scope.draw_rect_at(
                    rect(size * 0.25, size * 0.25, size * 0.5, size * 0.5),
                    Brush::solid(Color::from_rgb_u8(240, 240, 90)),
                );
            })
        }) else {
            return;
        };
        assert_eq!(with.depth_passes, depth_passes, "{fills} fills");
        assert_same_pixels(&with.pixels, &without.pixels);
    }
}
