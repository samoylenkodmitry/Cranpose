//! A text drawn again in a rect of another size takes its glyph run from the
//! cache: a run places its glyphs from the text's origin, whatever the size
//! of the rect around them.

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, PrimitiveNode, ProjectiveTransform, RenderNode},
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, Size};

use crate::{
    shared_test_support,
    support::{self, text_node},
};

const WIDTH: u32 = 220;
const HEIGHT: u32 = 40;

fn page(texts: Vec<RenderNode>) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let mut children = vec![support::solid_rect(frame, Color::BLACK)];
    children.extend(texts);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        children,
    )
}

fn text_rect(width: f32) -> Rect {
    Rect {
        x: 8.0,
        y: 8.0,
        width,
        height: 24.0,
    }
}

/// `count` distinct labels in a grid of 2 by 2 point cells.
fn many_texts_frame(count: usize) -> LayerNode {
    let columns = WIDTH as usize / 2;
    page(
        (0..count)
            .map(|index| {
                let rect = Rect {
                    x: (index % columns * 2) as f32,
                    y: (index / columns * 2) as f32,
                    width: 2.0,
                    height: 2.0,
                };
                text_node(index, &format!("{index}"), rect, 2.0)
            })
            .collect(),
    )
}

fn runs_collected(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> u32 {
    renderer.scene_mut().describe(graph);
    renderer
        .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
        .expect("frame renders");
    renderer
        .last_frame_stats()
        .expect("frame stats")
        .text_glyph_runs_collected
}

#[test]
fn a_text_drawn_again_in_a_narrower_rect_reuses_its_glyph_run() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping glyph run reuse: headless WGPU init failed: {err}");
            return;
        }
    };
    let mut draw = |text: RenderNode| {
        renderer.scene_mut().describe(&page(vec![text]));
        let pixels = renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("frame renders")
            .pixels;
        let collected = renderer
            .last_frame_stats()
            .expect("frame stats")
            .text_glyph_runs_collected;
        (pixels, collected)
    };

    let wide = text_node(7, "Ticker 123.45", text_rect(200.0), 16.0);
    // The same layout in a narrower rect, as a text keeps its layout while
    // its width moves without breaking it otherwise.
    let mut narrow = wide.clone();
    if let RenderNode::Primitive(entry) = &mut narrow
        && let PrimitiveNode::Text(text) = &mut entry.node
    {
        text.rect = text_rect(150.0);
    }
    let (wide, collected) = draw(wide);
    assert_eq!(collected, 1, "the first frame lays the text's run out");
    let (narrow, collected) = draw(narrow);
    assert_eq!(collected, 0, "a narrower rect takes the run from the cache");
    assert!(wide == narrow, "the text paints the same pixels");
    let (_, collected) = draw(text_node(7, "Ticker 123.46", text_rect(150.0), 16.0));
    assert_eq!(collected, 1, "a changed text lays its run out again");
}

#[test]
fn a_frame_of_more_texts_than_the_cache_floor_keeps_every_run_for_the_next() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping many text runs: headless WGPU init failed: {err}");
            return;
        }
    };
    // More texts than the cache's floor of 1,024 runs: the first frame
    // lays every run out, then sizes the cache to hold them.
    let frame = many_texts_frame(1_600);
    let first = runs_collected(&mut renderer, &frame);
    assert!(first > 1_024, "the first frame lays out its runs: {first}");
    let second = runs_collected(&mut renderer, &frame);
    let third = runs_collected(&mut renderer, &frame);
    assert_eq!(
        (second, third),
        (0, 0),
        "later frames take every run from the cache"
    );
}

// At 13 sp, 10 'B' glyphs place 'H' at local x = 84.49999237, which crosses a
// half-pixel boundary when added to integer origin 64 before rounding.
const BOUNDARY_SAMPLE: &str = "BBBBBBBBBBH";
const BOUNDARY_ORIGIN_X: u32 = 64;
const BOUNDARY_ORIGIN_Y: u32 = 8;
const BOUNDARY_BOX_W: u32 = 130;
const BOUNDARY_BOX_H: u32 = 24;

fn boundary_rect(x: u32) -> Rect {
    Rect {
        x: x as f32,
        y: BOUNDARY_ORIGIN_Y as f32,
        width: BOUNDARY_BOX_W as f32,
        height: BOUNDARY_BOX_H as f32,
    }
}

fn crop_boundary_box(pixels: &[u8], start_x: u32) -> Vec<u8> {
    let box_w = BOUNDARY_BOX_W as usize;
    let box_h = BOUNDARY_BOX_H as usize;
    let start_y = BOUNDARY_ORIGIN_Y as usize;
    let mut out = Vec::with_capacity(box_w * box_h * 4);
    for row in start_y..start_y + box_h {
        let from = (row * WIDTH as usize + start_x as usize) * 4;
        out.extend_from_slice(&pixels[from..from + box_w * 4]);
    }
    out
}

fn paint_boundary_static_software(origin_x: u32) -> Vec<u8> {
    use cranpose_render_common::{
        glyph_mask::GlyphMaskCache,
        text_canvas::{TextPixelRows, TextPixelWindow},
        text_fonts::TextFonts,
        text_raster::{TextRasterRequest, paint_text},
    };
    use cranpose_ui::{
        AppContext, TextLayoutOptions,
        text::{AnnotatedString, SpanStyle, TextStyle, TextUnit},
    };

    let mut pixels = vec![[0u8, 0, 0, 255]; (BOUNDARY_BOX_W as usize) * (BOUNDARY_BOX_H as usize)];
    let style = TextStyle::from_span_style(SpanStyle {
        color: Some(Color::WHITE),
        font_size: TextUnit::Sp(13.0),
        ..Default::default()
    });
    let fonts = TextFonts::from_fonts_or_default(&[support::TEST_FONT]);
    let annotated = AnnotatedString::from(BOUNDARY_SAMPLE);
    let prepared = AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(fonts.resolver());
        cranpose_ui::text::prepare_text_layout(
            &annotated,
            &style,
            TextLayoutOptions::default(),
            None,
        )
    });
    let painted = paint_text(
        TextRasterRequest::new(
            &prepared.layout,
            &annotated,
            boundary_rect(origin_x),
            &style,
            Color::WHITE,
            1.0,
        ),
        Some(&mut GlyphMaskCache::with_capacity_at_least_one(64)),
        TextPixelWindow {
            pixels: TextPixelRows::Rgba(&mut pixels),
            stride: BOUNDARY_BOX_W as usize,
            width: BOUNDARY_BOX_W,
            height: BOUNDARY_BOX_H,
        },
    );
    assert!(
        painted,
        "static software path paints directly into RGBA window"
    );
    pixels.into_flattened()
}

#[test]
fn text_at_integer_origin_draws_same_bytes_after_cache_eviction() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping eviction rounding test: headless WGPU init failed: {err}");
            return;
        }
    };
    let mut draw = |graph: &LayerNode| {
        renderer.scene_mut().describe(graph);
        let pixels = renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("frame renders")
            .pixels;
        let collected = renderer
            .last_frame_stats()
            .expect("frame stats")
            .text_glyph_runs_collected;
        (pixels, collected)
    };

    let at_zero_node = text_node(11, BOUNDARY_SAMPLE, boundary_rect(0), 13.0);
    let mut at_offset_node = at_zero_node.clone();
    if let RenderNode::Primitive(entry) = &mut at_offset_node
        && let PrimitiveNode::Text(text) = &mut entry.node
    {
        text.rect = boundary_rect(BOUNDARY_ORIGIN_X);
    }
    let at_zero_graph = page(vec![at_zero_node]);
    let at_offset_graph = page(vec![at_offset_node]);
    let blank = page(vec![]);

    let (at_zero, collected) = draw(&at_zero_graph);
    assert_eq!(collected, 1, "first frame collects run at origin 0");
    let (before_eviction, collected) = draw(&at_offset_graph);
    assert_eq!(collected, 0, "moved text reuses cached glyph run");

    // Past the text item entries' 90 idle frames, which outlive the glyph
    // runs' 30, so the returning text prepares its run anew.
    for _ in 0..95 {
        let _: (Vec<u8>, u32) = draw(&blank);
    }

    let (after_eviction, collected) = draw(&at_offset_graph);
    drop(renderer);
    assert_eq!(
        collected, 1,
        "idle frames evict the cached glyph run so origin {BOUNDARY_ORIGIN_X} collects fresh"
    );
    assert_eq!(
        after_eviction, before_eviction,
        "text at integer origin {BOUNDARY_ORIGIN_X} must draw the same pixels before and after cache eviction"
    );
    assert_eq!(
        crop_boundary_box(&after_eviction, BOUNDARY_ORIGIN_X),
        crop_boundary_box(&at_zero, 0),
        "atlas text at integer origin {BOUNDARY_ORIGIN_X} must match origin 0 byte for byte"
    );
}

#[test]
fn atlas_and_software_text_paths_draw_same_bytes_at_integer_origin() {
    use cranpose_ui::text::{ParagraphStyle, SpanStyle, TextMotion, TextStyle, TextUnit};

    let (atlas_pixels, atlas_stats, software_pixels, software_stats, zero_pixels) = {
        let mut renderer = match support::headless_renderer_unencoded() {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping atlas/software parity test: headless WGPU init failed: {err}");
                return;
            }
        };
        let atlas_node = text_node(21, BOUNDARY_SAMPLE, boundary_rect(BOUNDARY_ORIGIN_X), 13.0);
        let mut software_node =
            text_node(22, BOUNDARY_SAMPLE, boundary_rect(BOUNDARY_ORIGIN_X), 13.0);
        if let RenderNode::Primitive(entry) = &mut software_node
            && let PrimitiveNode::Text(text) = &mut entry.node
        {
            text.text_style = cranpose_ui::text::SharedTextStyle::new(TextStyle {
                span_style: SpanStyle {
                    color: Some(Color::WHITE),
                    font_size: TextUnit::Sp(13.0),
                    ..Default::default()
                },
                paragraph_style: ParagraphStyle {
                    text_motion: Some(TextMotion::Animated),
                    ..Default::default()
                },
            });
        }

        renderer.scene_mut().describe(&page(vec![atlas_node]));
        let atlas_pixels = renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("atlas frame renders")
            .pixels;
        let atlas_stats = renderer.last_frame_stats().expect("atlas stats");

        renderer.scene_mut().describe(&page(vec![software_node]));
        let software_pixels = renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("software fallback frame renders")
            .pixels;
        let software_stats = renderer.last_frame_stats().expect("software stats");

        let zero_node = text_node(23, BOUNDARY_SAMPLE, boundary_rect(0), 13.0);
        renderer.scene_mut().describe(&page(vec![zero_node]));
        let zero_pixels = renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("origin zero frame renders")
            .pixels;
        drop(renderer);
        (
            atlas_pixels,
            atlas_stats,
            software_pixels,
            software_stats,
            zero_pixels,
        )
    };
    assert_eq!(atlas_stats.text_glyph_runs_collected, 1);
    assert_eq!(atlas_stats.text_image_cache_misses, 0);
    assert_eq!(software_stats.text_image_cache_misses, 1);

    assert_eq!(
        atlas_pixels, software_pixels,
        "atlas path and software fallback path must draw identical bytes at integer origin {BOUNDARY_ORIGIN_X}"
    );
    assert_eq!(
        crop_boundary_box(&software_pixels, BOUNDARY_ORIGIN_X),
        crop_boundary_box(&zero_pixels, 0),
        "software fallback path at integer origin {BOUNDARY_ORIGIN_X} must match atlas origin 0 byte for byte"
    );
    assert_eq!(
        crop_boundary_box(&atlas_pixels, BOUNDARY_ORIGIN_X),
        paint_boundary_static_software(BOUNDARY_ORIGIN_X),
        "GPU atlas path and static software path must draw identical bytes at integer origin {BOUNDARY_ORIGIN_X}"
    );
}

#[test]
fn many_unique_texts_past_direct_admit_stay_cached_by_node_and_admit_repeated_runs() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping past-direct-admit text runs: headless WGPU init failed: {err}");
            return;
        }
    };
    let columns = WIDTH as usize / 2;
    let unique_count = 2_200usize;
    let expected_first_runs = u32::try_from(unique_count + 2).expect("count fits in u32");
    let cell = |index: usize| Rect {
        x: (index % columns * 2) as f32,
        y: ((index / columns) % (HEIGHT as usize / 2) * 2) as f32,
        width: 2.0,
        height: 2.0,
    };
    let mut nodes: Vec<RenderNode> = (0..unique_count)
        .map(|index| text_node(index, &format!("u{index}"), cell(index), 2.0))
        .collect();
    // Three distinct nodes share one laid-out label past the direct-admission floor:
    // the first records the key; the second admits it; the third hits the cache.
    let repeated = text_node(unique_count, "repeat-label", cell(unique_count), 2.0);
    nodes.push(repeated.clone());
    for offset in 1..3 {
        let id = unique_count + offset;
        let mut copy = repeated.clone();
        if let RenderNode::Primitive(entry) = &mut copy
            && let PrimitiveNode::Text(text) = &mut entry.node
        {
            text.set_node_id(cranpose_core::NodeId(id));
            text.rect = cell(id);
        }
        nodes.push(copy);
    }
    let frame = page(nodes);
    let first = runs_collected(&mut renderer, &frame);
    let second = runs_collected(&mut renderer, &frame);
    let third = runs_collected(&mut renderer, &frame);
    drop(renderer);
    assert_eq!(
        first, expected_first_runs,
        "repeated label past direct-admission floor should admit on second use and hit on third"
    );
    assert_eq!(
        (second, third),
        (0, 0),
        "subsequent frames draw every node without re-collecting runs"
    );
}
