// Every pixel a text's glyphs cover lies within two device pixels of the
// text's ink bounds, at any root scale and from any fractional origin: the
// margin the rounded clip's corner test grows those bounds by.

use cranpose_core::NodeId;
use cranpose_render_common::graph::TextPrimitiveNode;
use cranpose_ui::{
    TextLayoutOptions,
    text::{AnnotatedString, FontStyle, FontWeight, SpanStyle, TextStyle, TextUnit},
};
use cranpose_ui_graphics::{Color, Point, Rect};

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
    support::with_layout(TextPrimitiveNode::new(
        cranpose_render_common::graph::TextPrimitiveSpec {
            node_id: NodeId(89_201),
            rect: Rect {
                x: origin.x,
                y: origin.y,
                width: 160.0,
                height: 40.0,
            },
            render_text: std::sync::Arc::clone(AnnotatedString::from(text).render_string()),
            text_style: cranpose_ui::text::SharedTextStyle::new(TextStyle::from_span_style(style)),
            font_size: 18.0,
            overflow: TextLayoutOptions::default().overflow,
            clip: None,
            paint: Default::default(),
            layout: Default::default(),
        },
    ))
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
                for (root_scale, device) in [
                    (1.0_f32, (WIDTH, HEIGHT)),
                    (1.25, (WIDTH * 5 / 4, HEIGHT * 5 / 4)),
                    (3.0, (WIDTH * 3, HEIGHT * 3)),
                ] {
                    let frame = support::capture_text_on_white(
                        &mut renderer,
                        &node,
                        ((WIDTH, HEIGHT), device),
                        root_scale,
                    );
                    let (left, top) = (ink.x * root_scale, ink.y * root_scale);
                    let (right, bottom) = (
                        (ink.x + ink.width) * root_scale,
                        (ink.y + ink.height) * root_scale,
                    );
                    let mut covered = 0;
                    for (index, pixel) in frame.pixels.as_chunks::<4>().0.iter().enumerate() {
                        if pixel[..3] == [255, 255, 255] {
                            continue;
                        }
                        covered += 1;
                        let index = u32::try_from(index).expect("pixel index");
                        let (x, y) = ((index % frame.width) as f32, (index / frame.width) as f32);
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
