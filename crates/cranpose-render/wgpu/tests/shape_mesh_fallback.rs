//! While a shape's pipeline compiles, its draw takes triangles the CPU
//! tessellated: the first frame shows every shape, each with its colours
//! and within the antialiasing at its edges, and the frames after it draw
//! the shapes with their pipelines as those land.

use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CompileHoldGuard, RenderStatsSnapshot};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, CornerRadii, DrawScope, DrawScopeDefault, DrawStyle,
    GraphicsLayer, LayerShape, Path, Point, Rect, RoundedCornerShape, Size, Stroke, StrokeCap,
    StrokeJoin,
};
use support::SIZE;

use crate::{shared_test_support, support};

/// A root scale that puts edges between whole pixels.
const ROOT_SCALE: f32 = 1.25;

/// A clipped layer, smaller than the frame, whose draw run holds the shapes
/// `record` draws: the clip cuts some of them.
fn graph(record: impl FnOnce(&mut DrawScopeDefault)) -> LayerNode {
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(SIZE as f32, SIZE as f32), &mut recording);
    record(&mut scope);
    support::moved_to(
        Point::new(11.25, 7.5),
        LayerNode {
            cache_policy: CachePolicy::None,
            size: Size::new(183.0, 171.0),
            clip_to_bounds: true,
            children: vec![RenderNode::DrawRun(DrawRunNode::new(
                PrimitivePhase::BeforeChildren,
                scope.into_primitives(),
            ))],
            ..LayerNode::default()
        },
    )
}

/// Solid arcs, discs, rounded rects and strokes, with lines of every cap
/// and a stroked circle and arc.
fn solid_shapes(scope: &mut DrawScopeDefault) {
    support::record_solid_scene(scope);
    let brush = Brush::solid(Color(0.95, 0.6, 0.2, 1.0));
    for (index, cap) in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square]
        .into_iter()
        .enumerate()
    {
        let x = 70.0 + index as f32 * 17.0;
        scope.draw_line(
            brush.clone(),
            Point::new(x, 60.0),
            Point::new(x + 30.0, 150.0),
            Stroke {
                width: 1.0 + index as f32 * 2.5,
                cap,
                join: StrokeJoin::Miter,
            },
        );
    }
    let ring = Stroke {
        width: 2.5,
        ..Stroke::default()
    };
    scope.draw_circle_stroked(brush.clone(), Point::new(170.0, 160.0), 30.0, ring);
    scope.draw_arc(brush, Point::new(60.0, 175.0), 24.0, 0.4, 3.9, ring);
}

/// A grid of 1,600 small stroked rounded rects: about 77,000 fallback
/// corners in one pass, more than 16-bit indices name from one vertex.
fn many_shapes(scope: &mut DrawScopeDefault) {
    let brush = Brush::solid(Color(0.3, 0.75, 0.55, 1.0));
    for row in 0..40 {
        for column in 0..40 {
            scope.draw_round_rect_at_stroked(
                Rect {
                    x: 12.0 + column as f32 * 4.75,
                    y: 8.0 + row as f32 * 4.5,
                    width: 3.5,
                    height: 3.25,
                },
                brush.clone(),
                CornerRadii::uniform(1.25),
                Stroke {
                    width: 1.2,
                    ..Stroke::default()
                },
            );
        }
    }
}

/// Fills and outlines of nearly one size. Some two of them differ in their
/// width alone, others in their height, in the width of their outline or in
/// which corner is sharp. Each comes twice or more, at places and in colours of
/// its own.
fn like_shapes(scope: &mut DrawScopeDefault) {
    for index in 0..144u16 {
        let (column, row) = (index % 12, index / 12);
        let like = index % 60;
        let outline = [0.0, 1.5, 4.0][usize::from(like / 4 % 3)];
        let radius = |corner: u16| if like / 12 == corner { 0.0 } else { 2.5 };
        // An outline reaches half its width past the rect it is drawn on.
        let rect = Rect {
            x: 4.3 + f32::from(column) * 14.7 + outline * 0.5,
            y: 3.1 + f32::from(row) * 13.9 + outline * 0.5,
            width: if like % 2 == 0 { 12.0 } else { 9.0 } - outline,
            height: if like / 2 % 2 == 0 { 11.5 } else { 9.5 } - outline,
        };
        let radii = CornerRadii {
            top_left: radius(0),
            top_right: radius(1),
            bottom_right: radius(2),
            bottom_left: radius(3),
        };
        let color = Color(0.25 + f32::from(column) * 0.06, 0.9, 0.3, 1.0);
        let brush = if index % 7 == 0 {
            Brush::linear_gradient(vec![color, Color(0.9, 0.2, 0.9, 1.0)])
        } else {
            Brush::solid(color)
        };
        if outline > 0.0 {
            scope.draw_round_rect_at_stroked(rect, brush, radii, Stroke::new(outline));
        } else {
            scope.draw_round_rect_at(rect, brush, radii);
        }
    }
}

/// Path fills, each drawn in upright slices: a wave of many narrow ones that
/// the layer's clip cuts on three sides, a shape with a hole, and a gradient.
fn path_fills(scope: &mut DrawScopeDefault) {
    let scope: &mut dyn DrawScope = scope;
    let mut wave = Path::new();
    wave.move_to(Point::new(-6.0, 190.0));
    for step in 0..=60u8 {
        let along = f32::from(step) / 60.0;
        let height = 130.0 + 45.0 * (along * 19.0).sin();
        wave.line_to(Point::new(-6.0 + 200.0 * along, height));
    }
    wave.line_to(Point::new(194.0, 190.0));
    wave.close();
    scope.draw_path(
        &wave,
        Brush::linear_gradient(vec![Color(0.2, 0.9, 0.3, 1.0), Color(0.3, 0.2, 0.9, 1.0)]),
        DrawStyle::Fill,
    );
    let mut holed = Path::new();
    for contour in [
        [(20.0, 10.0), (120.0, 25.0), (100.0, 95.0), (12.0, 70.0)],
        [(45.0, 35.0), (40.0, 62.0), (85.0, 72.0), (80.0, 42.0)],
    ] {
        for (index, (x, y)) in contour.into_iter().enumerate() {
            let at = Point::new(x, y);
            if index == 0 {
                holed.move_to(at);
            } else {
                holed.line_to(at);
            }
        }
        holed.close();
    }
    scope.draw_path(
        &holed,
        Brush::solid(Color(0.95, 0.6, 0.2, 1.0)),
        DrawStyle::Fill,
    );
}

/// Two rows of small layers, each of which cuts the discs and the outline that
/// its run draws past its edges. Those of the second row have round corners and
/// draw together, so no scissor cuts for them.
fn cut_shapes() -> LayerNode {
    let layers = (0..12u16).map(|index| {
        let mut recording = cranpose_ui_graphics::CommandRecording::default();
        let mut scope = DrawScopeDefault::new(Size::new(24.0, 40.0), &mut recording);
        let brush = Brush::solid(Color(0.95, 0.6, 0.2, 1.0));
        scope.draw_circle(brush.clone(), Point::new(22.0, 12.0), 11.0);
        scope.draw_circle(brush.clone(), Point::new(4.0, 34.0), 9.0);
        let outline = Rect {
            x: 9.0,
            y: 22.0,
            width: 30.0,
            height: 12.0,
        };
        scope.draw_round_rect_at_stroked(
            outline,
            brush,
            CornerRadii::uniform(5.0),
            Stroke::new(3.0),
        );
        let (column, row) = (f32::from(index % 6), f32::from(index / 6));
        RenderNode::Layer(Box::new(support::moved_to(
            Point::new(9.4 + column * 31.0, 20.0 + row * 60.0),
            LayerNode {
                cache_policy: CachePolicy::None,
                size: Size::new(24.0, 40.0),
                clip_to_bounds: index < 6,
                graphics_layer: GraphicsLayer {
                    clip: index >= 6,
                    shape: LayerShape::Rounded(RoundedCornerShape::uniform(0.5)),
                    ..GraphicsLayer::default()
                }
                .into(),
                children: vec![RenderNode::DrawRun(DrawRunNode::new(
                    PrimitivePhase::BeforeChildren,
                    scope.into_primitives(),
                ))],
                ..LayerNode::default()
            },
        )))
    });
    LayerNode {
        cache_policy: CachePolicy::None,
        size: Size::new(SIZE as f32, SIZE as f32),
        children: layers.collect(),
        ..LayerNode::default()
    }
}

/// The first frame of `graph` on a renderer whose mesh stand-in landed on an
/// earlier shape screen, with none of `graph`'s own shape pipelines ready yet.
fn first_and_landed(graph: &LayerNode) -> (Vec<u8>, RenderStatsSnapshot, Vec<u8>) {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::prime_mesh_fallback(&mut renderer, SIZE);
    // A loaded machine may compile a pipeline before the frame draws.
    let hold = CompileHoldGuard::install();
    let first = capture(&mut renderer, graph);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    drop(hold);
    let landed = support::capture_settled(&mut renderer, |renderer| {
        renderer.scene_mut().describe(graph);
        renderer
            .capture_frame_with_scale(SIZE, SIZE, ROOT_SCALE)
            .expect("capture")
    });
    (first, stats, landed.pixels)
}

fn capture(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> Vec<u8> {
    renderer.scene_mut().describe(graph);
    renderer
        .capture_frame_with_scale(SIZE, SIZE, ROOT_SCALE)
        .expect("capture")
        .pixels
}

/// Levels a pixel inside a shape or between shapes may differ by.
const INSIDE: u8 = 32;

/// Levels an edge pixel may differ by: its coverage, not a whole pixel of
/// the shape, as an edge drawn a pixel off would.
const EDGE: u8 = 160;

/// The pixels where `first` differs from `landed` by more than [`INSIDE`]
/// and no neighbour of the pixel in `landed` differs from it by as much:
/// differences away from every edge.
fn differing_inside(first: &[u8], landed: &[u8]) -> Vec<(usize, usize)> {
    let side = SIZE as usize;
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        let at = (y * side + x) * 4;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    };
    let apart = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > INSIDE);
    let mut inside = Vec::new();
    for y in 0..side {
        for x in 0..side {
            let drawn = pixel(landed, x, y);
            if !apart(pixel(first, x, y), drawn) {
                continue;
            }
            let on_edge = (y.saturating_sub(1)..(y + 2).min(side)).any(|ny| {
                (x.saturating_sub(1)..(x + 2).min(side))
                    .any(|nx| apart(pixel(landed, nx, ny), drawn))
            });
            if !on_edge {
                inside.push((x, y));
            }
        }
    }
    inside
}

/// Asserts the first frame drew the graph's shapes as fallback triangles
/// and that those show what the shapes' own pipelines show.
fn assert_fallback_matches(graph: &LayerNode) {
    let (first, stats, landed) = first_and_landed(graph);
    assert!(
        stats.shape_pipeline_fallback_draws > 0,
        "the first frame must draw shapes while their pipelines compile: {stats:?}"
    );
    assert_eq!(stats.placeholder_draws, 0, "no shape is left out");
    let inside = differing_inside(&first, &landed);
    assert!(
        inside.is_empty(),
        "the fallback differs away from the edges at {inside:?}"
    );
    let moved = support::pixels_differing_beyond(SIZE, &first, &landed, EDGE);
    assert!(
        moved.is_empty(),
        "edges moved: {}",
        support::describe_differing(&moved)
    );
}

#[test]
fn a_first_frame_draws_solid_shapes_as_their_pipelines_do() {
    assert_fallback_matches(&graph(solid_shapes));
}

#[test]
fn a_first_frame_draws_path_fills_as_their_pipelines_do() {
    assert_fallback_matches(&graph(path_fills));
}

#[test]
fn a_first_frame_draws_more_corners_than_one_index_range_holds() {
    assert_fallback_matches(&graph(many_shapes));
}

#[test]
fn a_first_frame_draws_shapes_that_are_nearly_alike_each_as_it_is() {
    assert_fallback_matches(&graph(like_shapes));
}

#[test]
fn a_first_frame_cuts_shapes_at_the_edges_of_their_layers() {
    assert_fallback_matches(&cut_shapes());
}

/// A scaled surface of its own starts between two pixels of the window, and so
/// do all the pixels it paints.
#[test]
fn a_first_frame_cuts_shapes_in_a_surface_between_pixels() {
    for (scale, place) in [(0.8, 3.3), (0.9, 2.45), (1.1, 4.7)] {
        let side = SIZE as f32;
        let end = side * scale + place;
        let surface = LayerNode {
            transform_to_parent: ProjectiveTransform::from_rect_to_quad(
                Rect::from_size(Size::new(side, side)),
                [[place, place], [end, place], [place, end], [end, end]],
            ),
            graphics_layer: GraphicsLayer {
                scale,
                compositing_strategy: CompositingStrategy::Offscreen,
                ..GraphicsLayer::default()
            }
            .into(),
            ..cut_shapes()
        };
        assert_fallback_matches(&support::page_graph(
            SIZE,
            SIZE,
            vec![RenderNode::Layer(Box::new(surface))],
        ));
    }
}

#[test]
fn a_first_frame_draws_gradients_with_their_colours() {
    assert_fallback_matches(&graph(support::record_mixed_scene));
}

#[test]
fn fractional_coverage_edge_preserves_unquantized_color_precision() {
    let side = 64u32;
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(side as f32, side as f32), &mut recording);
    scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: side as f32,
            height: side as f32,
        },
        Brush::solid(Color::BLACK),
    );
    // 1. A 0.8 px stroke centered on `x = 20.5`: stroked pipelines are not
    //    pre-warmed at startup, so the first frame renders through fallback
    //    triangles with vertex coverage 0.8 (`0.1 * 0.8 * 255 = 20.4` -> 20;
    //    pre-quantizing 0.1 to 26/255 before coverage would yield 20.8 -> 21).
    // 2. A rounded rect with straight left edge at `x = 40.29`: at pixel
    //    center `(40.5, 22.5)` the SDF smoothstep evaluates `t = 0.71`,
    //    coverage `0.71^2 * (3 - 2*0.71) = 0.7965`: `0.1 * 0.7965 * 255 = 20.31`
    //    -> byte 20 (pre-quantizing 0.1 to 26/255 would yield 20.71 -> byte 21).
    scope.draw_rect_at_stroked(
        Rect {
            x: 20.5,
            y: 12.0,
            width: 12.0,
            height: 20.0,
        },
        Brush::solid(Color(0.1, 0.3, 0.7, 1.0)),
        Stroke::new(0.8),
    );
    scope.draw_round_rect_at(
        Rect {
            x: 40.29,
            y: 12.0,
            width: 16.0,
            height: 20.0,
        },
        Brush::solid(Color(0.1, 0.3, 0.7, 1.0)),
        CornerRadii::uniform(4.0),
    );
    let scene = LayerNode {
        cache_policy: CachePolicy::None,
        size: Size::new(side as f32, side as f32),
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            scope.into_primitives(),
        ))],
        ..LayerNode::default()
    };
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::prime_mesh_fallback(&mut renderer, side);
    renderer.scene_mut().describe(&scene);
    let fallback = renderer
        .capture_frame_with_scale(side, side, 1.0)
        .expect("fallback capture");
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert!(
        stats.shape_pipeline_fallback_draws > 0,
        "first frame must render through fallback triangles: {stats:?}"
    );
    let settled = support::capture_settled(&mut renderer, |renderer| {
        renderer.scene_mut().describe(&scene);
        renderer
            .capture_frame_with_scale(side, side, 1.0)
            .expect("settled capture")
    });
    drop(renderer);
    let stroke_at = ((22 * side + 20) * 4) as usize;
    assert_eq!(
        fallback.pixels[stroke_at],
        20,
        "fallback edge must quantize once after coverage: {:?}",
        &fallback.pixels[stroke_at..stroke_at + 4]
    );
    let edge_at = ((22 * side + 40) * 4) as usize;
    assert_eq!(
        settled.pixels[edge_at],
        20,
        "shape pipeline edge must preserve unquantized colour precision: {:?}",
        &settled.pixels[edge_at..edge_at + 4]
    );
}

#[test]
fn scaled_one_unit_rectangle_preserves_unquantized_color_precision() {
    let side = 64u32;
    let scale = 0.8f32;
    let logical = side as f32 / scale;
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(logical, logical), &mut recording);
    scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: logical,
            height: logical,
        },
        Brush::solid(Color::BLACK),
    );
    // One logical unit wide scaled by 0.8 spans device x in [10.2, 11.0],
    // covering 80% of pixel (10, 20): 0.1 * 0.8 * 255 = 20.4 -> 20 (snapping
    // 0.1 to 26/255 before coverage would yield 20.8 -> 21).
    scope.draw_rect_at(
        Rect {
            x: 12.75,
            y: 12.5,
            width: 1.0,
            height: 25.0,
        },
        Brush::solid(Color(0.1, 0.3, 0.7, 1.0)),
    );
    let scene = LayerNode {
        cache_policy: CachePolicy::None,
        size: Size::new(logical, logical),
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            scope.into_primitives(),
        ))],
        ..LayerNode::default()
    };
    let mut renderer = support::headless_renderer().expect("GPU required");
    let settled = support::capture_settled(&mut renderer, |renderer| {
        renderer.scene_mut().describe(&scene);
        renderer
            .capture_frame_with_scale(side, side, scale)
            .expect("scaled capture")
    });
    drop(renderer);
    let at = ((20 * side + 10) * 4) as usize;
    assert_eq!(
        settled.pixels[at],
        20,
        "scaled 1-unit rectangle must preserve unquantized colour precision: {:?}",
        &settled.pixels[at..at + 4]
    );
}

#[test]
fn rounded_clip_over_opaque_rect_preserves_unquantized_color_precision() {
    let side = 64u32;
    let mut background = cranpose_ui_graphics::CommandRecording::default();
    let mut bg_scope = DrawScopeDefault::new(Size::new(side as f32, side as f32), &mut background);
    bg_scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: side as f32,
            height: side as f32,
        },
        Brush::solid(Color::BLACK),
    );
    let mut fill = cranpose_ui_graphics::CommandRecording::default();
    let mut fill_scope = DrawScopeDefault::new(Size::new(40.0, 40.0), &mut fill);
    fill_scope.draw_rect_at(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 40.0,
        },
        Brush::solid(Color(0.1, 0.3, 0.7, 1.0)),
    );
    let clipped = shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 40.0,
        },
        ProjectiveTransform::translation(10.0, 10.0),
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(12.0)),
            ..GraphicsLayer::default()
        },
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            fill_scope.into_primitives(),
        ))],
    );
    let scene = LayerNode {
        cache_policy: CachePolicy::None,
        size: Size::new(side as f32, side as f32),
        children: vec![
            RenderNode::DrawRun(DrawRunNode::new(
                PrimitivePhase::BeforeChildren,
                bg_scope.into_primitives(),
            )),
            RenderNode::Layer(Box::new(clipped)),
        ],
        ..LayerNode::default()
    };
    let mut renderer = support::headless_renderer().expect("GPU required");
    let settled = support::capture_settled(&mut renderer, |renderer| {
        renderer.scene_mut().describe(&scene);
        renderer
            .capture_frame_with_scale(side, side, 1.0)
            .expect("rounded clip capture")
    });
    drop(renderer);
    // Pixel (11, 16) sits on the top-left radius-12 clip arc centered at
    // (22, 22): distance sqrt(10.5^2 + 5.5^2) = 11.853, coverage 0.7141, so
    // 0.1 * 0.7141 * 255 = 18.21 -> 18 (pre-snapping 0.1 to 26/255 yields 19).
    let at = ((16 * side + 11) * 4) as usize;
    assert_eq!(
        settled.pixels[at],
        18,
        "rounded clip edge over opaque rect must preserve unquantized colour precision: {:?}",
        &settled.pixels[at..at + 4]
    );
}
