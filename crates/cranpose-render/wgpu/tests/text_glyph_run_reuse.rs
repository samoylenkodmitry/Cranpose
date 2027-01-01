//! A text drawn again in a rect of another size takes its quads from the
//! cache: they stand from the text's origin, whatever the size of the rect
//! around them.

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, PrimitiveNode, ProjectiveTransform, RenderNode},
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, Size};

use crate::{
    shared_test_support,
    support::{self, text_node, text_node_in},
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

fn frames_of(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
    count: usize,
) -> Vec<Vec<u8>> {
    renderer.scene_mut().describe(graph);
    (0..count)
        .map(|_| {
            let frame = renderer.capture_frame_with_scale(WIDTH, HEIGHT, 1.0);
            frame.expect("each quad reaches the GPU").pixels
        })
        .collect()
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
fn a_text_drawn_again_in_a_narrower_rect_reuses_its_quads() {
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
        text.set_rect(text_rect(150.0));
    }
    let (wide, collected) = draw(wide);
    assert_eq!(collected, 1, "the first frame writes the text's quads");
    let (narrow, collected) = draw(narrow);
    assert_eq!(
        collected, 0,
        "a narrower rect takes the quads from the cache"
    );
    assert!(wide == narrow, "the text paints the same pixels");
    let (_, collected) = draw(text_node(7, "Ticker 123.46", text_rect(150.0), 16.0));
    assert_eq!(collected, 1, "a changed text writes its quads again");
}

// Long texts keep their quads on the GPU from the second frame on, one after the
// other in one buffer. An odd number of quads is no whole number of the steps in
// which that buffer maps.
#[test]
fn long_texts_of_odd_lengths_show_the_same_in_each_frame() {
    let text = |node: usize, glyphs: usize| {
        let letters = "Theyalldrawagain".chars().cycle().take(glyphs);
        let lines: Vec<String> = letters
            .collect::<Vec<char>>()
            .chunks(43)
            .map(|line| line.iter().collect())
            .collect();
        let rect = Rect {
            x: 2.0 + 73.0 * node as f32,
            y: 1.0,
            width: 70.0,
            height: 38.0,
        };
        text_node(node, &lines.join("\n"), rect, 3.0)
    };
    let texts = vec![text(0, 301), text(1, 303), text(2, 305)];
    let frames = frames_of(
        &mut support::headless_renderer().expect("GPU required"),
        &page(texts),
        4,
    );
    let first = &frames[0];
    for text in 0..3 {
        let place = |at: usize| at / 4 % WIDTH as usize / 73 == text;
        assert!(
            (0..first.len()).any(|at| place(at) && at % 4 == 0 && first[at] > 60),
            "the text {text} shows"
        );
    }
    for (number, frame) in frames.iter().enumerate() {
        assert!(frame == first, "frame {number} shows the texts again");
    }
}

#[test]
fn a_reused_paragraph_tracks_the_alpha_of_its_layer() {
    let mut renderer = support::headless_renderer().expect("GPU required");
    let rect = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let words = "One paragraph on a moving layer\nThe second line stays in place\nThe last line stays visible";
    let text = text_node_in(Color::from_rgb_u8(36, 145, 240), 7, words, rect, 8.0);
    let mut draw = |alpha| {
        let layer = shared_test_support::layer_node(
            rect,
            ProjectiveTransform::identity(),
            GraphicsLayer {
                alpha,
                ..GraphicsLayer::default()
            },
            vec![text.clone()],
        );
        let page = page(vec![RenderNode::Layer(Box::new(layer))]);
        let frames = frames_of(&mut renderer, &page, 3);
        assert!(frames.iter().all(|frame| *frame == frames[0]));
        frames.into_iter().next().expect("first frame")
    };
    let opaque = draw(1.0);
    let translucent = draw(0.375);
    assert!(translucent != opaque);
    assert!(draw(1.0) == opaque);
    assert!(draw(0.375) == translucent);
}

#[test]
fn undoing_an_edit_restores_the_paragraph_pixels() {
    let mut renderer = support::headless_renderer().expect("GPU required");
    let paragraph = |word: &str| {
        let text = format!(
            "First line of a long paragraph\nThe middle line reads {word}\nThe last line stays in place"
        );
        let rect = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
        page(vec![text_node(7, &text, rect, 9.0)])
    };
    let original = paragraph("zero");
    let first = frames_of(&mut renderer, &original, 1)
        .pop()
        .expect("first frame");
    for word in [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ] {
        let changed = frames_of(&mut renderer, &paragraph(word), 1);
        assert!(changed[0] != first, "the edit to {word} must show");
    }
    let frames = frames_of(&mut renderer, &original, 3);
    drop(renderer);
    for restored in frames {
        assert!(restored == first, "undo must restore every pixel");
    }
}

// A text that moves by whole pixels under a clip that stands still: whole at
// first, then past each edge of the clip and of the page, then whole again. Its
// box changes its height on the way. A box too low for its letters cuts them.
#[test]
fn a_text_that_moves_past_the_edges_of_a_clip_is_cut_as_a_new_one_there() {
    const PLACES: [(f32, f32, f32); 12] = [
        (60.0, 8.0, 24.0),
        (61.0, 9.0, 24.0),
        (120.0, 9.0, 24.0),
        (62.0, 9.0, 24.0),
        (24.0, 9.0, 24.0),
        (62.0, 9.0, 24.0),
        (62.0, 1.0, 24.0),
        (62.0, 9.0, 24.0),
        (62.0, 24.0, 24.0),
        (62.0, 9.0, 24.0),
        (63.0, 9.0, 1.0),
        (200.0, 9.0, 24.0),
    ];
    let window = Rect {
        x: 40.0,
        y: 6.0,
        width: 120.0,
        height: 28.0,
    };
    let layer = |clip| GraphicsLayer {
        clip,
        ..GraphicsLayer::default()
    };
    for (font_size, clip, scale) in [
        (13.0, true, 1),
        (14.0, true, 2),
        (15.0, true, 3),
        (16.0, false, 1),
    ] {
        let mut renderer = support::headless_renderer().expect("headless renderer");
        let mut draw = |mut text: RenderNode, (x, y, height): (f32, f32, f32)| {
            if let RenderNode::Primitive(entry) = &mut text
                && let PrimitiveNode::Text(text) = &mut entry.node
            {
                text.set_rect(Rect {
                    x: x - window.x,
                    y: y - window.y,
                    width: 90.0,
                    height,
                });
            }
            let window = RenderNode::Layer(Box::new(shared_test_support::layer_node(
                Rect::from_size(window.size()),
                ProjectiveTransform::translation(window.x, window.y),
                layer(clip),
                vec![text],
            )));
            renderer.scene_mut().describe(&page(vec![window]));
            let frame =
                renderer.capture_frame_with_scale(WIDTH * scale, HEIGHT * scale, scale as f32);
            let stats = renderer.last_frame_stats().expect("frame stats");
            let collected = stats.text_glyph_runs_collected;
            (frame.expect("frame renders").pixels, collected)
        };
        let text = |node| text_node(node, "Ticker gjpq", text_rect(90.0), font_size);
        let moving = text(1);
        for (at, place) in PLACES.into_iter().enumerate() {
            let (moved, collected) = draw(moving.clone(), place);
            assert!(at == 0 || collected == 0, "the text keeps its quads");
            let (new, _) = draw(text(100 + at), place);
            assert!(
                moved == new,
                "{font_size} sp at {place:?}, clip {clip}, scale {scale}"
            );
            draw(moving.clone(), place);
        }
    }
}

#[test]
fn a_frame_of_many_texts_keeps_their_quads_for_the_next() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping many text runs: headless WGPU init failed: {err}");
            return;
        }
    };
    let frame = many_texts_frame(1_600);
    let first = runs_collected(&mut renderer, &frame);
    assert_eq!(
        first, 1_600,
        "the first frame writes the quads of every text"
    );
    let second = runs_collected(&mut renderer, &frame);
    let third = runs_collected(&mut renderer, &frame);
    drop(renderer);
    assert_eq!(
        (second, third),
        (0, 0),
        "later frames take the quads of every text from the cache"
    );
}

#[test]
fn a_text_in_a_clear_color_draws_no_quads() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping a clear text: headless WGPU init failed: {err}");
            return;
        }
    };
    let mut quads_in = |color: Color| {
        let text = text_node_in(color, 7, "Ticker 123.45", text_rect(200.0), 16.0);
        renderer.scene_mut().describe(&page(vec![text]));
        renderer
            .capture_frame_with_scale(WIDTH, HEIGHT, 1.0)
            .expect("frame renders");
        let stats = renderer.last_frame_stats().expect("frame stats");
        stats.text_glyph_atlas_hits
    };
    assert_eq!(quads_in(Color(1.0, 1.0, 1.0, 0.0)), 0);
    assert_eq!(quads_in(Color(1.0, 1.0, 1.0, 0.5)), 12);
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
        text.set_rect(boundary_rect(BOUNDARY_ORIGIN_X));
    }
    let at_zero_graph = page(vec![at_zero_node]);
    let at_offset_graph = page(vec![at_offset_node]);
    let blank = page(vec![]);

    let (at_zero, collected) = draw(&at_zero_graph);
    assert_eq!(collected, 1, "the first frame writes the quads at origin 0");
    let (before_eviction, collected) = draw(&at_offset_graph);
    assert_eq!(collected, 0, "a moved text takes its quads from the cache");

    // Past the 90 idle frames for which the cache keeps a text's quads.
    for _ in 0..95 {
        let _: (Vec<u8>, u32) = draw(&blank);
    }

    let (after_eviction, collected) = draw(&at_offset_graph);
    drop(renderer);
    assert_eq!(
        collected, 1,
        "the text comes back to origin {BOUNDARY_ORIGIN_X} after its quads left the cache"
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

const SIZE_COLUMNS: u32 = 8;
const SIZES: u32 = SIZE_COLUMNS * 5;
const SIZE_CELL: u32 = 64;
const SIZES_WIDTH: u32 = SIZE_COLUMNS * SIZE_CELL;
const SIZES_HEIGHT: u32 = SIZES / SIZE_COLUMNS * SIZE_CELL;

// The index of the size that `cell` shows in `frame`: each moves on by a cell
// in each frame.
fn size_index(cell: u32, frame: u32) -> usize {
    ((cell + frame) % SIZES) as usize
}

// Two letters in each cell, the upper one drawn first in every other frame.
// They stand 1,024 glyph ids apart in their font, so a table of up to as many
// slots holds one of them at a time.
fn letters_frame(frame: u32) -> LayerNode {
    let letters = |cell: u32| {
        let mut letters = [("a", 0), ("\u{288}", 1)].map(|(letter, row)| {
            let rect = Rect {
                x: (cell % SIZE_COLUMNS * SIZE_CELL) as f32,
                y: (cell / SIZE_COLUMNS * SIZE_CELL + row * SIZE_CELL / 2) as f32,
                width: SIZE_CELL as f32,
                height: (SIZE_CELL / 2) as f32,
            };
            let node = (frame * SIZES + cell) * 2 + row;
            let size = 6.0 + size_index(cell, frame) as f32 * 0.5;
            text_node(node as usize, letter, rect, size)
        });
        if frame % 2 == 1 {
            letters.reverse();
        }
        letters
    };
    shared_test_support::layer_node(
        Rect::from_size(Size::new(SIZES_WIDTH as f32, SIZES_HEIGHT as f32)),
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        (0..SIZES).flat_map(letters).collect(),
    )
}

// Every text stands in a node of its own, so each frame looks all of its
// glyphs up: in more styles than a frame remembers, and by the last frame in
// more than there are slots for the places of glyphs.
#[test]
fn a_text_in_one_of_many_styles_draws_alike_in_every_frame() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping texts in many styles: headless WGPU init failed: {err}");
            return;
        }
    };
    let mut draw = |frame: u32| {
        renderer.scene_mut().describe(&letters_frame(frame));
        renderer
            .capture_frame_with_scale(SIZES_WIDTH, SIZES_HEIGHT, 1.0)
            .expect("frame renders")
            .pixels
    };
    let frames: Vec<Vec<u8>> = (0..14).map(&mut draw).collect();
    drop(renderer);

    let mut first: Vec<Option<Vec<u8>>> = vec![None; SIZES as usize];
    for (frame, pixels) in (0..).zip(&frames) {
        for cell in 0..SIZES {
            let mut shown = Vec::new();
            for y in 0..SIZE_CELL {
                let row = (cell / SIZE_COLUMNS * SIZE_CELL + y) * SIZES_WIDTH
                    + cell % SIZE_COLUMNS * SIZE_CELL;
                shown.extend_from_slice(&pixels[row as usize * 4..(row + SIZE_CELL) as usize * 4]);
            }
            let size = size_index(cell, frame);
            match &first[size] {
                Some(first) => assert!(*first == shown, "size {size} in frame {frame}"),
                None => first[size] = Some(shown),
            }
        }
    }
}
