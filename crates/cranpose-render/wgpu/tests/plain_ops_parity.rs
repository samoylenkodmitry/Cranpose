//! Parity between the direct slice op loop and the general merged-item loop,
//! plus end-to-end rendering through the native >= 2 MiB bulk upload path.

use cranpose_render_common::graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode};
use cranpose_ui::{
    Alignment, ContentScale, Image,
    text::{SpanStyle, TextUnit},
};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, ImageBitmap, Rect};
use support::page::*;

use crate::support;

const WIDTH: u32 = 240;
const HEIGHT: u32 = 180;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SceneMode {
    Plain,
    WithOffscreenImage,
}

fn label(color: Color, size: f32) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(color),
        font_size: TextUnit::Sp(size),
        ..Default::default()
    })
}

fn offscreen_image() -> ImageBitmap {
    ImageBitmap::from_rgba8(2, 2, [255, 0, 255, 255].repeat(4)).expect("solid offscreen image")
}

#[composable]
fn SharedCards(mode: SceneMode) {
    let palette = [
        Color(0.86, 0.28, 0.24, 1.0),
        Color(0.22, 0.64, 0.36, 1.0),
        Color(0.24, 0.42, 0.88, 1.0),
        Color(0.75, 0.56, 0.18, 0.72),
    ];
    FramePage(WIDTH, HEIGHT, Color(0.08, 0.09, 0.14, 1.0), move || {
        for idx in 0..8usize {
            let x = 10.0 + (idx % 4) as f32 * 56.0;
            let y = 10.0 + (idx / 4) as f32 * 78.0;
            Box(
                rect_modifier([x, y, 48.0, 68.0])
                    .background(palette[idx % palette.len()])
                    .rounded_corners(8.0),
                BoxSpec::default(),
                move || {
                    Text(
                        format!("c{idx}"),
                        rect_modifier([6.0, 8.0, 36.0, 16.0]),
                        label(Color::WHITE, 11.0),
                    );
                    Box(
                        rect_modifier([6.0, 36.0, 36.0, 22.0])
                            .background(Color(0.12, 0.14, 0.2, 0.9))
                            .rounded_corners(4.0),
                        BoxSpec::default(),
                        move || {
                            Text(
                                format!("#{idx}"),
                                rect_modifier([4.0, 3.0, 28.0, 14.0]),
                                label(Color(0.92, 0.94, 0.98, 1.0), 10.0),
                            );
                        },
                    );
                },
            );
        }
        if matches!(mode, SceneMode::WithOffscreenImage) {
            Image(
                offscreen_image(),
                None,
                rect_modifier([WIDTH as f32 + 64.0, HEIGHT as f32 + 64.0, 4.0, 4.0]),
                Alignment::CENTER,
                ContentScale::FillBounds,
                1.0,
                None,
            );
        }
    });
}

#[composable]
fn PlainCardsPage() {
    SharedCards(SceneMode::Plain);
}

#[composable]
fn MergeItemsCardsPage() {
    SharedCards(SceneMode::WithOffscreenImage);
}

#[test]
fn plain_ops_direct_loop_matches_merge_items_pixels_and_batches() {
    let Some((plain, plain_stats)) = support::warm_app_frame(PlainCardsPage, WIDTH, HEIGHT) else {
        return;
    };
    let Some((merged, merged_stats)) = support::warm_app_frame(MergeItemsCardsPage, WIDTH, HEIGHT)
    else {
        return;
    };
    let differing = support::differing_pixels(WIDTH, &plain.pixels, &merged.pixels);
    assert!(
        differing.is_empty(),
        "direct slice loop diverged from merge_items: {}",
        support::describe_differing(&differing)
    );
    assert_eq!(plain_stats.draw_calls, merged_stats.draw_calls);
    assert_eq!(plain_stats.shape_passes, merged_stats.shape_passes);
    assert_eq!(plain_stats.text_passes, merged_stats.text_passes);
    assert_eq!(
        plain_stats.shape_interior_draws,
        merged_stats.shape_interior_draws
    );
}

const BULK_COLS: u32 = 200;
const BULK_ROWS: u32 = 170;
// 34,000 * 64 B = 2,176,000 B (> 2 MiB native bulk upload threshold).
const BULK_RECTS: u32 = BULK_COLS * BULK_ROWS;

fn bulk_color_u8(index: u32) -> [u8; 4] {
    [
        u8::try_from((index * 37 + 29) % 200 + 40).expect("red fits u8"),
        u8::try_from((index * 73 + 53) % 200 + 40).expect("green fits u8"),
        u8::try_from((index * 113 + 97) % 200 + 40).expect("blue fits u8"),
        255,
    ]
}

fn bulk_rect_graph(count: u32) -> LayerNode {
    let primitives = (0..count)
        .map(|index| {
            let x = (index % BULK_COLS) as f32;
            let y = (index / BULK_COLS) as f32;
            let [r, g, b, a] = bulk_color_u8(index);
            DrawPrimitive::Rect {
                rect: Rect {
                    x,
                    y,
                    width: 1.0,
                    height: 1.0,
                },
                brush: Brush::solid(Color::from_rgba_u8(r, g, b, a)),
                stroke: None,
            }
        })
        .collect();
    support::page_graph(
        BULK_COLS,
        BULK_ROWS,
        vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            primitives,
        ))],
    )
}

fn pixel_at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * BULK_COLS + x) * 4) as usize;
    [
        pixels[offset],
        pixels[offset + 1],
        pixels[offset + 2],
        pixels[offset + 3],
    ]
}

#[test]
fn bulk_copied_arena_upload_renders_every_record_accurately() {
    let mut renderer = match support::headless_renderer_copying_uploads() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping bulk arena upload test: headless WGPU init failed: {err}");
            return;
        }
    };
    let large = bulk_rect_graph(BULK_RECTS);
    let first = support::capture_graph(&mut renderer, &large, BULK_COLS, BULK_ROWS);
    for index in [0, 1, 1024, BULK_RECTS / 2, BULK_RECTS - 2, BULK_RECTS - 1] {
        let x = index % BULK_COLS;
        let y = index / BULK_COLS;
        let actual = pixel_at(&first.pixels, x, y);
        let expect_u8 = bulk_color_u8(index);
        for channel in 0..4 {
            assert!(
                actual[channel].abs_diff(expect_u8[channel]) <= 2,
                "rect {index} at ({x}, {y}): expected {expect_u8:?}, got {actual:?}"
            );
        }
    }
    let small = bulk_rect_graph(1);
    support::capture_graph(&mut renderer, &small, BULK_COLS, BULK_ROWS);
    let again = support::capture_graph(&mut renderer, &large, BULK_COLS, BULK_ROWS);
    drop(renderer);
    assert!(
        first.pixels == again.pixels,
        "re-rendering the >= 2 MiB arena frame matches the first render"
    );
}
