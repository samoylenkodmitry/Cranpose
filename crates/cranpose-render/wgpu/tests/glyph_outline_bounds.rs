// Every pixel a text's glyphs cover lies within two device pixels of the
// text's ink bounds, at any root scale and from any fractional origin: the
// margin the rounded clip's corner test grows those bounds by.

use cranpose_core::NodeId;
use cranpose_render_common::graph::{
    PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode, TextPrimitiveNode,
};
use cranpose_ui::{
    TextLayoutOptions,
    text::{AnnotatedString, FontStyle, FontWeight, SpanStyle, TextStyle, TextUnit},
};
use cranpose_ui_graphics::{Color, Point, Rect};
use support::{page_graph, solid_rect};

use crate::support;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 100;
// How far past the ink bounds a glyph may cover pixels, in device pixels.
const GLYPH_PIXEL_REACH: f32 = 2.0;

// `text` drawn black at 18 pixels in `span` from `origin`.
fn text_at(text: &str, span: &SpanStyle, origin: Point) -> TextPrimitiveNode {
    let style = SpanStyle {
        color: Some(Color::BLACK),
        font_size: TextUnit::Sp(18.0),
        ..span.clone()
    };
    support::with_layout(TextPrimitiveNode {
        node_id: NodeId(89_201),
        rect: Rect {
            x: origin.x,
            y: origin.y,
            width: 160.0,
            height: 40.0,
        },
        render_text: std::sync::Arc::clone(AnnotatedString::from(text).render_string()),
        text_style: std::sync::Arc::new(TextStyle::from_span_style(style)),
        font_size: 18.0,
        overflow: TextLayoutOptions::default().overflow,
        clip: None,
        paint: Default::default(),
        layout: Default::default(),
    })
}

#[test]
fn glyphs_cover_no_pixel_farther_than_two_device_pixels_past_their_ink_bounds() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping glyph outline bounds: no adapter");
        return;
    };
    let spans = [
        SpanStyle::default(),
        SpanStyle {
            font_weight: Some(FontWeight::BOLD),
            ..SpanStyle::default()
        },
        SpanStyle {
            font_style: Some(FontStyle::Italic),
            ..SpanStyle::default()
        },
    ];
    let mut farthest = f32::MIN;
    for text in [
        "Hamburgefonstiv fjq|",
        "A\u{302}\u{302}\u{302}g\u{323}\u{323}",
    ] {
        for span in &spans {
            for origin in [Point::new(10.0, 40.0), Point::new(10.3, 40.6)] {
                let node = text_at(text, span, origin);
                let ink = node.ink_bounds().expect("a plain text has ink bounds");
                for root_scale in [1.0_f32, 1.25, 3.0] {
                    let (width, height) = (
                        (WIDTH as f32 * root_scale) as u32,
                        (HEIGHT as f32 * root_scale) as u32,
                    );
                    let page = Rect {
                        x: 0.0,
                        y: 0.0,
                        width: WIDTH as f32,
                        height: HEIGHT as f32,
                    };
                    let graph = page_graph(
                        WIDTH,
                        HEIGHT,
                        vec![
                            solid_rect(page, Color::WHITE),
                            RenderNode::Primitive(PrimitiveEntry {
                                phase: PrimitivePhase::BeforeChildren,
                                node: PrimitiveNode::Text(Box::new(node.clone())),
                            }),
                        ],
                    );
                    let frame = support::capture_settled(&mut renderer, |renderer| {
                        support::capture_graph_with_scale(
                            renderer, &graph, width, height, root_scale,
                        )
                    });
                    let (left, top) = (ink.x * root_scale, ink.y * root_scale);
                    let (right, bottom) = (
                        (ink.x + ink.width) * root_scale,
                        (ink.y + ink.height) * root_scale,
                    );
                    let mut covered = 0;
                    for (index, pixel) in frame.pixels.chunks_exact(4).enumerate() {
                        if pixel[..3] == [255, 255, 255] {
                            continue;
                        }
                        covered += 1;
                        let index = u32::try_from(index).expect("pixel index");
                        let (x, y) = ((index % width) as f32, (index / width) as f32);
                        let past = (left - x)
                            .max(x + 1.0 - right)
                            .max(top - y)
                            .max(y + 1.0 - bottom);
                        farthest = farthest.max(past);
                        assert!(
                            past <= GLYPH_PIXEL_REACH,
                            "{text:?} {span:?} from {origin:?} at {root_scale}: pixel ({x}, {y}) lies {past} px past the ink bounds {ink:?}"
                        );
                    }
                    assert!(covered > 0, "{text:?} at {root_scale} draws");
                }
            }
        }
    }
    eprintln!("glyph pixels reach at most {farthest} device px past their ink bounds");
}
