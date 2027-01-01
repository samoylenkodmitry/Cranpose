use std::sync::atomic::{AtomicBool, Ordering};

use cranpose_render_common::{
    graph::{LayerNode, PrimitiveNode, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_ui::text::{SpanStyle, TextUnit};
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect, Size};
use support::page::*;

use crate::{shared_test_support, support};

const FRAME_WIDTH: u32 = 240;
const FRAME_HEIGHT: u32 = 250;
const PAGE: Color = Color(1.0, 1.0, 1.0, 1.0);
const INK: Color = Color(0.1, 0.2, 0.8, 1.0);
/// Label boxes: `x`, `y` and height in points, all off the pixel grid, 70
/// points wide. Each is too short for the lines its label wraps into and
/// ends partway through the second one's glyphs; boxes lie 60 points apart,
/// so no label's lines reach another box even shown whole.
const LABELS: [[f32; 3]; 8] = [
    [6.3, 4.4, 23.6],
    [124.6, 4.4, 24.3],
    [6.3, 64.2, 25.1],
    [124.6, 64.2, 22.7],
    [6.3, 124.7, 23.4],
    [124.6, 124.7, 24.8],
    [6.3, 184.1, 24.2],
    [124.6, 184.1, 23.1],
];
const LABEL_WIDTH: f32 = 70.0;

/// Whether the labels are held to their boxes' heights, so their wrapped
/// lines run past them and they clip themselves, or given room to show whole.
static HELD: AtomicBool = AtomicBool::new(true);

#[composable]
fn LabelsPage() {
    FramePage(FRAME_WIDTH, FRAME_HEIGHT, PAGE, || {
        let held = HELD.load(Ordering::Relaxed);
        for (index, [x, y, height]) in LABELS.into_iter().enumerate() {
            let height = if held { height } else { FRAME_HEIGHT as f32 };
            Box(
                rect_modifier([x, y, LABEL_WIDTH, height]),
                BoxSpec::default(),
                move || {
                    Text(
                        format!("label {index} wraps past its box"),
                        Modifier::empty(),
                        TextStyle::from_span_style(SpanStyle {
                            color: Some(INK),
                            font_size: TextUnit::Sp(13.0),
                            ..Default::default()
                        }),
                    );
                },
            );
        }
    });
}

fn capture(
    held: bool,
) -> Option<(
    cranpose_render_wgpu::CapturedFrame,
    cranpose_render_wgpu::RenderStatsSnapshot,
)> {
    HELD.store(held, Ordering::Relaxed);
    support::warm_app_frame(LabelsPage, FRAME_WIDTH, FRAME_HEIGHT)
}

/// Whether pixel (`x`, `y`) lies `margin` pixels or more inside a label's box
/// (a positive margin) or outside every box (a negative one, measured out).
fn within_labels(x: usize, y: usize, margin: f32) -> bool {
    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
    LABELS.iter().any(|[left, top, height]| {
        x >= left + margin
            && x < left + LABEL_WIDTH - margin
            && y >= top + margin
            && y < top + height - margin
    })
}

#[test]
fn labels_their_boxes_clip_draw_together_as_their_scissors_drew_them() {
    let Some((held, held_stats)) = capture(true) else {
        return;
    };
    let (whole, _) = capture(false).expect("headless WGPU init failed mid-suite");
    let page = [255u8; 4];
    for (index, (held_pixel, whole_pixel)) in held
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(whole.pixels.as_chunks::<4>().0)
        .enumerate()
    {
        let (x, y) = (index % FRAME_WIDTH as usize, index / FRAME_WIDTH as usize);
        if within_labels(x, y, 2.0) {
            assert_eq!(
                held_pixel, whole_pixel,
                "({x}, {y}): inside its box a held label shows its lines as they are"
            );
        } else if !within_labels(x, y, -2.0) {
            assert_eq!(
                held_pixel, &page,
                "({x}, {y}): nothing of a held label shows past its box"
            );
        }
    }
    assert!(
        held.pixels != whole.pixels,
        "the held labels' lines ran past their boxes"
    );
    support::check_golden(
        "clipped_labels",
        &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/clipped_text/clipped_labels.png"),
        (FRAME_WIDTH, FRAME_HEIGHT),
        &held.pixels,
        "clipped text must cover the pixels its scissor passed, with the same texels",
    );
    assert!(
        held_stats.draw_calls < LABELS.len() as u32,
        "the clipped labels draw together, not one call each: {held_stats:?}"
    );
}

const FADED_PAGE: (u32, u32) = (160, 80);
const FADED_CARD: Size = Size {
    width: 60.0,
    height: 20.0,
};
const FADED_PLACE: Point = Point { x: 40.4, y: 20.3 };
const FADED_SCALE: f32 = 2.0;
const PAN: f32 = 1.0;

// A faded card of twice its size in a panned page. It draws in a surface of
// its own, whose pixels lie between those of its text. The text shows within
// `clip`, in the points of the card.
fn faded_card(clip: Rect) -> LayerNode {
    let bounds = Rect::from_size(FADED_CARD);
    let ink = Rect::from_origin_size(Point::new(2.0, 2.0), Size::new(56.0, 16.0));
    let RenderNode::Primitive(mut text) = support::text_node(1, "MNWHMNWHMNWH", ink, 9.0) else {
        panic!("a text is one primitive")
    };
    let PrimitiveNode::Text(primitive) = &mut text.node else {
        panic!("a text is one primitive")
    };
    primitive.set_clip(Some(clip));
    let graphics = GraphicsLayer {
        alpha: 0.7,
        scale_x: FADED_SCALE,
        scale_y: FADED_SCALE,
        ..GraphicsLayer::default()
    };
    let card = shared_test_support::layer_node(
        bounds,
        layer_transform_to_parent(bounds, FADED_PLACE, &graphics),
        graphics,
        vec![
            support::solid_rect(bounds, Color(0.2, 0.22, 0.3, 1.0)),
            RenderNode::Primitive(text),
        ],
    );
    let (width, height) = FADED_PAGE;
    let mut page = shared_test_support::layer_node(
        Rect::from_size(Size::new(width as f32, height as f32)),
        ProjectiveTransform::translation(PAN, 0.0),
        GraphicsLayer::default(),
        vec![RenderNode::Layer(Box::new(card))],
    );
    page.translated_content_context = true;
    support::page_graph(width, height, vec![RenderNode::Layer(Box::new(page))])
}

// The device pixel at which the point `at` of the card lies. The card grows
// about its center.
fn on_page(at: Point) -> Point {
    let grown = |at: f32, size: f32| (at - size / 2.0).mul_add(FADED_SCALE, size / 2.0);
    Point::new(
        PAN + FADED_PLACE.x + grown(at.x, FADED_CARD.width),
        FADED_PLACE.y + grown(at.y, FADED_CARD.height),
    )
}

#[test]
fn a_clip_cuts_a_text_between_the_pixels_at_its_edges() {
    let mut renderer = support::headless_renderer().expect("GPU required");
    let (width, height) = FADED_PAGE;
    let mut shown_in = |right: f32, bottom: f32| {
        let page = faded_card(Rect::from_size(Size::new(right, bottom)));
        support::capture_graph_settled(&mut renderer, &page, width, height).pixels
    };
    let cut_at = Point::new(33.0, 8.5);
    let whole = shown_in(FADED_CARD.width, FADED_CARD.height);
    let empty = shown_in(1.0, 1.0);
    let cut = shown_in(cut_at.x, cut_at.y);
    let edge = on_page(cut_at);
    let (mut kept, mut dropped) = (0, 0);
    for (index, pixel) in cut.as_chunks::<4>().0.iter().enumerate() {
        let index_in_row = index % width as usize;
        let (x, y) = (
            index_in_row as f32 + 0.5,
            (index / width as usize) as f32 + 0.5,
        );
        let (whole, empty) = (
            &whole.as_chunks::<4>().0[index],
            &empty.as_chunks::<4>().0[index],
        );
        let ink = usize::from(whole != empty);
        if x < edge.x - 1.0 && y < edge.y - 1.0 {
            assert_eq!(pixel, whole, "({x}, {y}) lies within the clip");
            kept += ink;
        } else if x > edge.x + 1.0 || y > edge.y + 1.0 {
            assert_eq!(pixel, empty, "({x}, {y}) lies past the clip");
            dropped += ink;
        }
    }
    assert!(
        kept > 0 && dropped > 0,
        "the clip cuts the ink: {kept}, {dropped}"
    );
}

// Five rows of text from past the top left corner of `window` to past its
// bottom right one, scrolled by `scroll` both ways, which the window clips or
// shows whole. Each row starts elsewhere, so a clip cuts each in another place.
fn rows_in(window: Rect, scroll: f32, clip: bool) -> LayerNode {
    let rows = (0..5)
        .map(|row| {
            let rect = Rect {
                x: -9.0 - scroll - 3.0 * row as f32,
                y: 13.0f32.mul_add(row as f32, -6.0 - scroll),
                width: 122.0,
                height: 16.0,
            };
            support::text_node(row, "Wgjpq MNWH 01234", rect, 13.0)
        })
        .collect();
    let window = shared_test_support::layer_node(
        Rect::from_size(window.size()),
        ProjectiveTransform::translation(window.x, window.y),
        GraphicsLayer {
            clip,
            ..GraphicsLayer::default()
        },
        rows,
    );
    support::page_graph(
        ROWS_PAGE.0,
        ROWS_PAGE.1,
        vec![RenderNode::Layer(Box::new(window))],
    )
}

const ROWS_PAGE: (u32, u32) = (140, 96);

// How far the point (`x`, `y`) lies within `window`, scaled by `scale`, from
// its nearest edge.
fn depth_within(window: Rect, scale: f32, (x, y): (f32, f32)) -> f32 {
    (x - window.x * scale)
        .min((window.x + window.width) * scale - x)
        .min(y - window.y * scale)
        .min((window.y + window.height) * scale - y)
}

// Checks that `clipped` shows `whole` inside `window` and the ground of the
// page outside it, but for the pixels `margin` or less from its edges.
fn assert_shows_within(
    (window, scale, margin): (Rect, f32, f32),
    (clipped, whole): (&[u8], &[u8]),
    width: usize,
) {
    let whole = whole.as_chunks::<4>().0;
    let ground = whole[0];
    let (mut kept, mut dropped) = (0, 0);
    for (index, (clipped, whole)) in clipped.as_chunks::<4>().0.iter().zip(whole).enumerate() {
        let (x, y) = (index % width, index / width);
        let depth = depth_within(window, scale, (x as f32 + 0.5, y as f32 + 0.5));
        let ink = usize::from(*whole != ground);
        if depth > margin {
            assert_eq!(clipped, whole, "({x}, {y}) in {window:?} at {scale}");
            kept += ink;
        } else if depth < -margin {
            assert_eq!(clipped, &ground, "({x}, {y}) past {window:?} at {scale}");
            dropped += ink;
        }
    }
    assert!(
        kept > 0 && dropped > 0,
        "{window:?} at {scale} cuts ink: {kept}, {dropped}"
    );
}

#[test]
fn a_window_shows_the_pixels_of_its_texts_within_its_edges_and_no_others() {
    let mut renderer = support::headless_renderer().expect("GPU required");
    let window = |[x, y, width, height]: [f32; 4]| Rect {
        x,
        y,
        width,
        height,
    };
    let (width, height) = ROWS_PAGE;
    for (window, scale, size, margin) in [
        (window([30.0, 24.0, 62.0, 37.0]), 1.0, [width, height], 0.0),
        (
            window([31.0, 25.0, 57.0, 38.0]),
            2.0,
            [2 * width, 2 * height],
            0.0,
        ),
        (window([30.4, 24.3, 61.7, 36.9]), 1.0, [width, height], 1.0),
        (
            window([30.4, 24.3, 61.7, 36.9]),
            1.5,
            [width * 3 / 2, height * 3 / 2],
            1.0,
        ),
    ] {
        for scroll in 0..13u8 {
            let mut drawn = |clip| {
                let page = rows_in(window, f32::from(scroll), clip);
                let frame = support::capture_graph_with_scale(
                    &mut renderer,
                    &page,
                    size[0],
                    size[1],
                    scale,
                );
                let stats = renderer.last_frame_stats().expect("frame stats");
                (frame.pixels, stats.draw_calls)
            };
            let (whole, whole_draws) = drawn(false);
            let (clipped, draws) = drawn(true);
            assert_shows_within(
                (window, scale, margin),
                (&clipped, &whole),
                size[0] as usize,
            );
            assert_eq!(
                draws, whole_draws,
                "the parts of the rows that show in {window:?} at {scale} draw together"
            );
        }
    }
}
