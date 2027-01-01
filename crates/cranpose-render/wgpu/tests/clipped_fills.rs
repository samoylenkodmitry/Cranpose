use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, GraphicsLayer, LayerShape, Point, Rect, RoundedCornerShape,
};
use support::{brush_rect, page_graph, round_rect_fill, solid_rect};

use crate::{shared_test_support, support};

const WIDTH: u32 = 112;
const HEIGHT: u32 = 64;
const PAGE: Color = Color(0.95, 0.95, 0.92, 1.0);
const BADGE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 46.0,
    height: 60.0,
};
const CLIP: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 40.75,
    height: 40.25,
};
const AT: [Point; 2] = [Point { x: 1.0, y: 2.0 }, Point { x: 60.0, y: 2.0 }];
const IN_BADGE: Point = Point {
    x: 2.375,
    y: 5.4375,
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// A list's background larger than its clip, cards across the clip's edges, and
// dots smaller than a pixel, some of them on the clip's edges.
fn list() -> Vec<RenderNode> {
    let mut fills = vec![
        solid_rect(rect(-8.0, -8.0, 120.0, 90.0), Color(0.2, 0.3, 0.5, 1.0)),
        round_rect_fill(
            rect(-6.3, 3.1, 40.0, 14.2),
            Color(0.9, 0.4, 0.2, 0.7),
            5.0,
            None,
        ),
        round_rect_fill(
            rect(38.7, 21.6, 44.0, 30.0),
            Color(0.3, 0.8, 0.4, 1.0),
            9.0,
            None,
        ),
    ];
    for dot in 0..24u32 {
        let side = 0.2 + (dot % 6) as f32 * 0.3;
        let at = (dot as f32 * 2.69, (dot * 7 % 41) as f32 + dot as f32 * 0.13);
        fills.push(round_rect_fill(
            rect(at.0, at.1, side, side),
            Color(1.0, 0.9, 0.1, 1.0),
            if dot % 2 == 0 { 0.0 } else { side * 0.5 },
            None,
        ));
    }
    fills
}

fn clipped_to(shape: LayerShape) -> GraphicsLayer {
    GraphicsLayer {
        clip: true,
        shape,
        ..GraphicsLayer::default()
    }
}

// Two badges on the page, each a list in a layer with a surface of its own.
// The surfaces share a texture, so the fragments of their fills test the clip
// of `layer`, which lies between the pixels.
fn badges(layer: &GraphicsLayer, fills: &[RenderNode]) -> LayerNode {
    let badge = |x: f32, y: f32| {
        let clipped = LayerNode {
            translated_content_context: true,
            ..shared_test_support::layer_node(
                CLIP,
                ProjectiveTransform::translation(IN_BADGE.x, IN_BADGE.y),
                layer.clone(),
                fills.to_vec(),
            )
        };
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            BADGE,
            ProjectiveTransform::translation(x, y),
            GraphicsLayer {
                compositing_strategy: CompositingStrategy::Offscreen,
                ..GraphicsLayer::default()
            },
            vec![RenderNode::Layer(Box::new(clipped))],
        )))
    };
    page_graph(
        WIDTH,
        HEIGHT,
        vec![
            solid_rect(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), PAGE),
            badge(AT[0].x, AT[0].y),
            badge(AT[1].x, AT[1].y),
        ],
    )
}

// The pixels whose centres the clip holds show the fills as they are without a
// clip, and every other pixel shows the page.
#[test]
fn a_rect_clip_keeps_the_pixels_of_the_fills_it_holds() {
    let limits = wgpu::Limits::default();
    for storage_buffers in [limits.max_storage_buffers_per_shader_stage, 0] {
        let mut renderer = support::headless_renderer_with_limits(wgpu::Limits {
            max_storage_buffers_per_shader_stage: storage_buffers,
            ..limits.clone()
        })
        .expect("headless renderer");
        let mut draw = |graph: &LayerNode| {
            support::capture_graph_settled(&mut renderer, graph, WIDTH, HEIGHT).pixels
        };
        let clipped = draw(&badges(&clipped_to(LayerShape::Rectangle), &list()));
        let whole = draw(&badges(&GraphicsLayer::default(), &list()));
        let page = draw(&badges(&GraphicsLayer::default(), &[]));
        let mut held = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let clip_holds = AT.iter().any(|at| {
                    let left = x as f32 + 0.5 - at.x - IN_BADGE.x;
                    let top = y as f32 + 0.5 - at.y - IN_BADGE.y;
                    (0.0..=CLIP.width).contains(&left) && (0.0..=CLIP.height).contains(&top)
                });
                held += u32::from(clip_holds);
                let kept = if clip_holds { &whole } else { &page };
                let at = ((y * WIDTH + x) * 4) as usize;
                assert_eq!(
                    clipped[at..at + 4],
                    kept[at..at + 4],
                    "pixel {x} {y}, held by the clip: {clip_holds}"
                );
            }
        }
        assert_eq!(held, 2 * 41 * 41, "the clip holds its pixels");
    }
}

// One program draws the fills under a rect clip and those under a rounded one.
#[test]
fn fills_under_a_rect_clip_wait_for_no_pipeline_after_a_rounded_one() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let mut waits = |shape| {
        let graph = badges(&clipped_to(shape), &list());
        support::capture_waits(&mut renderer, &graph, WIDTH, HEIGHT).1
    };
    let rounded = LayerShape::Rounded(RoundedCornerShape::uniform(9.0));
    assert!(waits(rounded) > 0, "the first frame compiles");
    assert_eq!(waits(LayerShape::Rectangle), 0);
}

// The clip drawn first builds the program for both.
#[test]
fn a_rounded_clip_keeps_its_corners_after_a_rect_clip() {
    let clipped = |shape| badges(&clipped_to(shape), &list());
    let rounded = clipped(LayerShape::Rounded(RoundedCornerShape::uniform(9.0)));
    let rect = clipped(LayerShape::Rectangle);
    let last_of = |graphs: &[&LayerNode]| {
        let mut renderer = support::headless_renderer().expect("headless renderer");
        let mut pixels = Vec::new();
        for graph in graphs {
            pixels = support::capture_graph_settled(&mut renderer, graph, WIDTH, HEIGHT).pixels;
        }
        pixels
    };
    let corners = last_of(&[&rounded]);
    assert_ne!(corners, last_of(&[&rect]), "the clip rounds its corners");
    assert_eq!(corners, last_of(&[&rect, &rounded]));
}

// Solid fills and fills with a gradient share a draw under a rect clip as they
// do without one.
#[test]
fn a_rect_clip_leaves_the_draws_of_a_list_joined() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let gradient = |y: f32| {
        let colors = vec![Color::RED, Color::BLUE];
        let brush = Brush::vertical_gradient(colors, 0.0, 12.0);
        brush_rect(rect(-3.0, y, 50.0, 12.0), brush)
    };
    let mut fills = vec![gradient(4.5)];
    fills.extend(list().into_iter().take(3));
    fills.push(gradient(20.5));
    let mut draws = |layer| {
        let graph = badges(&layer, &fills);
        let (stats, _) = support::capture_waits(&mut renderer, &graph, WIDTH, HEIGHT);
        stats.draw_calls
    };
    assert_eq!(
        draws(clipped_to(LayerShape::Rectangle)),
        draws(GraphicsLayer::default())
    );
}

const SOLID_CACHE_W: u32 = 200;
const SOLID_CACHE_H: u32 = 120;

#[support::page::composable]
fn ClippedSolid(outer: [f32; 4], inner: [f32; 4], color: Color, radius: f32, alpha: f32) {
    use support::page::*;
    let mut modifier = rect_modifier(outer);
    if alpha < 1.0 {
        modifier = modifier.graphics_layer(move || GraphicsLayer {
            alpha,
            ..GraphicsLayer::default()
        });
    }
    if radius > 0.0 {
        modifier = modifier.rounded_corners(radius);
    }
    Box(modifier.clip_to_bounds(), BoxSpec::default(), move || {
        Box(
            rect_modifier(inner).background(color),
            BoxSpec::default(),
            || {},
        );
    });
}

#[support::page::composable]
fn AlternatingSolidFillScene() {
    use support::page::*;
    const BG: Color = Color(0.08, 0.08, 0.12, 1.0);
    const GREEN: Color = Color(0.1, 0.85, 0.2, 1.0);
    const BLUE: Color = Color(0.1, 0.3, 0.95, 1.0);
    const YELLOW: Color = Color(0.95, 0.9, 0.1, 1.0);
    const MAGENTA: Color = Color(0.95, 0.1, 0.85, 1.0);
    const CYAN: Color = Color(0.1, 0.9, 0.95, 1.0);
    const RED: Color = Color(0.95, 0.1, 0.1, 1.0);

    FramePage(SOLID_CACHE_W, SOLID_CACHE_H, BG, || {
        Box(
            rect_modifier([4.0, 4.0, 16.0, 12.0]).background(RED),
            BoxSpec::default(),
            || {},
        );
        // Alternating rect clips A -> B -> A with fractional origins.
        ClippedSolid(
            [28.3, 4.7, 32.0, 32.0],
            [0.0, 0.0, 56.0, 56.0],
            GREEN,
            0.0,
            1.0,
        );
        ClippedSolid(
            [76.6, 4.2, 32.0, 32.0],
            [0.0, 0.0, 56.0, 56.0],
            BLUE,
            0.0,
            1.0,
        );
        ClippedSolid(
            [28.3, 4.7, 32.0, 32.0],
            [8.0, 8.0, 16.0, 16.0],
            YELLOW,
            0.0,
            1.0,
        );
        // Distinct rounded clip radii beside each other.
        ClippedSolid(
            [28.0, 52.0, 36.0, 36.0],
            [0.0, 0.0, 56.0, 56.0],
            MAGENTA,
            12.0,
            1.0,
        );
        ClippedSolid(
            [76.0, 52.0, 36.0, 36.0],
            [0.0, 0.0, 56.0, 56.0],
            CYAN,
            3.0,
            1.0,
        );
        // Translucent layer inside a clip must not alias unpainted cache.
        ClippedSolid(
            [124.0, 4.0, 36.0, 36.0],
            [0.0, 0.0, 56.0, 56.0],
            RED,
            0.0,
            0.5,
        );
        // Large opaque solid fill occluding an earlier large solid fill.
        Box(
            rect_modifier([120.0, 48.0, 72.0, 64.0]).background(GREEN),
            BoxSpec::default(),
            || {},
        );
        Box(
            rect_modifier([128.0, 56.0, 56.0, 48.0]).background(BLUE),
            BoxSpec::default(),
            || {},
        );
    });
}

#[test]
fn alternating_clipped_rounded_and_alpha_solid_fills_stay_distinct() {
    let Some((frame, _)) =
        support::warm_app_frame(AlternatingSolidFillScene, SOLID_CACHE_W, SOLID_CACHE_H)
    else {
        return;
    };
    let px = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * SOLID_CACHE_W + x) * 4) as usize;
        [
            frame.pixels[i],
            frame.pixels[i + 1],
            frame.pixels[i + 2],
            frame.pixels[i + 3],
        ]
    };
    // Clip A keeps green border and yellow center, clips overflow at x=66.
    assert!(
        px(32, 8)[1] > 180 && px(32, 8)[0] < 60,
        "clip A border stays green: {:?}",
        px(32, 8)
    );
    assert!(
        px(44, 20)[0] > 200 && px(44, 20)[1] > 180 && px(44, 20)[2] < 60,
        "clip A center shows yellow: {:?}",
        px(44, 20)
    );
    assert!(
        px(66, 20)[0] < 40 && px(66, 20)[1] < 40,
        "clip A overflow is clipped: {:?}",
        px(66, 20)
    );
    // Clip B keeps blue inside and clips overflow at x=114.
    assert!(
        px(90, 20)[2] > 200 && px(90, 20)[1] < 100,
        "clip B interior is blue: {:?}",
        px(90, 20)
    );
    assert!(
        px(114, 20)[2] < 50,
        "clip B overflow is clipped: {:?}",
        px(114, 20)
    );
    // Rounded clip radius 12 leaves corner (30, 54) at background, radius 3 fills (78, 54) cyan.
    assert!(
        px(30, 54)[0] < 40 && px(30, 54)[2] < 50,
        "radius 12 corner stays background: {:?}",
        px(30, 54)
    );
    assert!(
        px(46, 70)[0] > 200 && px(46, 70)[2] > 180,
        "radius 12 center is magenta: {:?}",
        px(46, 70)
    );
    assert!(
        px(79, 55)[1] > 180 && px(79, 55)[2] > 200,
        "radius 3 corner stays cyan: {:?}",
        px(79, 55)
    );
    // Alpha 0.5 red over dark background blends to ~130 R (neither opaque ~242 nor background ~20).
    let alpha_px = px(140, 20);
    assert!(
        (80..190).contains(&alpha_px[0]),
        "alpha 0.5 fill blends instead of hitting opaque cache: {alpha_px:?}"
    );
    // Large occluding blue fill hides green center while green rim remains.
    assert!(
        px(124, 52)[1] > 180 && px(124, 52)[2] < 80,
        "outer large fill rim stays green: {:?}",
        px(124, 52)
    );
    assert!(
        px(150, 80)[2] > 200 && px(150, 80)[1] < 100,
        "inner large fill occludes center: {:?}",
        px(150, 80)
    );
}
