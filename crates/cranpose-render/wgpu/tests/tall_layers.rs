//! A layer longer than the largest texture of the device shows each of its
//! draws where it lies. The device can hold a part of the layer alone, so the
//! layer renders the part that the page shows.

use std::ops::Range;

use cranpose_render_common::graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{
    Color, CompositingStrategy, GraphicsLayer, LayerShape, Rect, RenderEffect, RoundedCornerShape,
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 200;
const HEIGHT: u32 = 240;
// The longest side of a texture on the small device.
const SMALL_SIDE: u32 = 2048;
const ROW: f32 = 40.0;
const LAYER_WIDTH: f32 = 160.0;
const LAYER_LEFT: f32 = 20.0;
// A column of pixels on the page that every layer covers.
const COLUMN: usize = 50;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// A color that none of the 200 rows before or after `row` has.
fn row_color(row: usize) -> [u8; 3] {
    let level = |part: usize| u8::try_from(40 + (part % 7) * 32).expect("a level fits a byte");
    [level(row), level(row / 7), level(row / 49)]
}

// The rows of a column, whose first one lies at the top.
fn rows(shown: Range<usize>, width: f32) -> Vec<RenderNode> {
    shown
        .enumerate()
        .map(|(place, row)| {
            let [red, green, blue] = row_color(row);
            support::solid_rect(
                rect(0.0, place as f32 * ROW, width, ROW),
                Color::from_rgb_u8(red, green, blue),
            )
        })
        .collect()
}

fn offscreen() -> GraphicsLayer {
    GraphicsLayer {
        compositing_strategy: CompositingStrategy::Offscreen,
        ..GraphicsLayer::default()
    }
}

fn column(
    (shown, width): (Range<usize>, f32),
    place: ProjectiveTransform,
    layer: GraphicsLayer,
    more: Vec<RenderNode>,
) -> LayerNode {
    let height = shown.len() as f32 * ROW;
    let mut children = rows(shown, width);
    children.extend(more);
    let mut column =
        shared_test_support::layer_node(rect(0.0, 0.0, width, height), place, layer, children);
    column.cache_policy = CachePolicy::Auto;
    support::page_graph(WIDTH, HEIGHT, vec![RenderNode::Layer(Box::new(column))])
}

fn small_device() -> support::LockedRenderer {
    support::headless_renderer_with_limits(wgpu::Limits {
        max_texture_dimension_2d: SMALL_SIDE,
        ..wgpu::Limits::default()
    })
    .expect("the tall layer test needs a GPU")
}

// Checks the color of every line of pixels that a row covers, where `row_top`
// is the place of a row on the page and `height` its height there. The lines
// next to another row may mix with it.
fn assert_rows(pixels: &[u8], count: usize, height: f32, row_top: impl Fn(usize) -> f32) {
    let mut seen = 0;
    for (y, line) in pixels.chunks(WIDTH as usize * 4).enumerate() {
        let middle = y as f32 + 0.5;
        let Some(row) = (0..count).find(|&row| {
            let from_top = middle - row_top(row);
            from_top > 3.0 && from_top < height - 3.0
        }) else {
            continue;
        };
        seen += 1;
        let drawn = &line[COLUMN * 4..COLUMN * 4 + 3];
        let expected = row_color(row);
        assert!(
            drawn.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "row {row} at {y} is {drawn:?} in place of {expected:?}"
        );
    }
    assert!(seen > HEIGHT / 2, "the page shows {seen} lines of rows");
}

#[test]
fn every_row_of_a_layer_past_the_longest_side_shows_where_it_lies() {
    let mut renderer = small_device();
    let count = 125;
    let end = HEIGHT as f32 - count as f32 * ROW;
    // Each place is drawn until its surface is kept, then the layer moves.
    for top in [0.0, -700.0, -703.0, -720.0, end + 40.0, end, 0.0] {
        let graph = column(
            (0..count, LAYER_WIDTH),
            ProjectiveTransform::translation(LAYER_LEFT, top),
            offscreen(),
            Vec::new(),
        );
        for _ in 0..4 {
            let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
            assert_rows(&frame.pixels, count, ROW, |row| top + row as f32 * ROW);
        }
        let stats = renderer.last_frame_stats().expect("frame statistics");
        assert!(stats.layer_cache_hits > 0, "no surface is kept: {stats:?}");
    }
    drop(renderer);
}

#[test]
fn a_layer_past_the_pixel_budget_shows_its_rows() {
    let mut renderer = support::headless_renderer().expect("the tall layer test needs a GPU");
    // 24 million pixels, whose sides both fit a texture.
    let (count, width) = (200, 3000.0);
    let end = HEIGHT as f32 - count as f32 * ROW;
    for top in [0.0, -3000.0, end] {
        let graph = column(
            (0..count, width),
            ProjectiveTransform::translation(0.0, top),
            offscreen(),
            Vec::new(),
        );
        let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
        assert_rows(&frame.pixels, count, ROW, |row| top + row as f32 * ROW);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        assert!(
            stats.pass_pixels < 4 * u64::from(WIDTH * HEIGHT),
            "the frame draws more than the page shows: {stats:?}"
        );
    }
    drop(renderer);
}

#[test]
fn a_tall_layer_off_the_pixel_grid_shows_its_rows() {
    let mut renderer = small_device();
    let (count, scale) = (125, 0.5);
    let end = HEIGHT as f32 - count as f32 * ROW * scale;
    for top in [0.0, -900.0, end] {
        // Half as tall at the same width, which no pixel grid holds.
        let place = ProjectiveTransform::from_rect_to_quad(
            rect(0.0, 0.0, 1.0, 1.0),
            [
                [LAYER_LEFT, top],
                [LAYER_LEFT + 1.0, top],
                [LAYER_LEFT, top + scale],
                [LAYER_LEFT + 1.0, top + scale],
            ],
        );
        let graph = column((0..count, LAYER_WIDTH), place, offscreen(), Vec::new());
        let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
        assert_rows(&frame.pixels, count, ROW * scale, |row| {
            top + row as f32 * ROW * scale
        });
    }
    drop(renderer);
}

// Columns of the rows `shown`, whose first row lies at `top`, that change what
// their rows look like: a name, the most that a level of a pixel may differ,
// and the page.
fn treated(shown: &Range<usize>, top: f32) -> Vec<(&'static str, u8, LayerNode)> {
    let tall = |top: f32, layer: GraphicsLayer, more: Vec<RenderNode>| {
        let place = ProjectiveTransform::translation(LAYER_LEFT, top);
        column((shown.clone(), LAYER_WIDTH), place, layer, more)
    };
    let half = GraphicsLayer {
        alpha: 0.5,
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(24.0)),
        ..offscreen()
    };
    let blurred = GraphicsLayer {
        render_effect: Some(RenderEffect::blur(20.0)),
        ..GraphicsLayer::default()
    };
    let inner = |layer: GraphicsLayer| {
        RenderNode::Layer(Box::new(shared_test_support::layer_node(
            rect(0.0, 0.0, 60.0, shown.len() as f32 * ROW),
            ProjectiveTransform::translation(70.0, 0.0),
            layer,
            rows(shown.start + 3..shown.end + 3, 60.0),
        )))
    };
    vec![
        ("half shown", 0, tall(top, half.clone(), Vec::new())),
        (
            "between pixels",
            1,
            tall(top + 0.25, half.clone(), Vec::new()),
        ),
        ("blurred", 1, tall(top, blurred.clone(), Vec::new())),
        ("nested", 0, tall(top, half.clone(), vec![inner(half)])),
        (
            "blurred inside",
            1,
            tall(top, offscreen(), vec![inner(blurred)]),
        ),
    ]
}

#[test]
fn a_tall_layer_looks_as_a_short_one_with_the_rows_that_show() {
    let mut renderer = small_device();
    let end = HEIGHT as f32 - 125.0 * ROW;
    // The short column holds every row that shows and some past the page.
    for (top, near) in [(0.0, 0..20), (-1910.0, 38..62), (end - 20.0, 105..125)] {
        let short_top = top + near.start as f32 * ROW;
        let tall = treated(&(0..125), top);
        let short = treated(&near, short_top);
        for ((name, tolerance, tall), (_, _, short)) in tall.iter().zip(&short) {
            let mut draw = |graph| {
                support::capture_drawn(&mut renderer, graph, WIDTH, HEIGHT)
                    .0
                    .pixels
            };
            let (tall, short) = (draw(tall), draw(short));
            assert!(support::distinct_colors(&short) > 4, "{name} drew nothing");
            support::assert_bytes_within(name, WIDTH, &tall, &short, *tolerance);
        }
    }
}
