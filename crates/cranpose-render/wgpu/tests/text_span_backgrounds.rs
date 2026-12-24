// A span's background draws behind its glyphs, also in a text whose own
// style paints nothing but its glyphs.

use cranpose_core::NodeId;
use cranpose_render_common::graph::TextPrimitiveNode;
use cranpose_ui::{
    TextLayoutOptions,
    text::{AnnotatedString, SpanStyle, TextStyle, TextUnit},
};
use cranpose_ui_graphics::{Color, Rect};

use crate::support;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 60;
const MARKED: Color = Color(1.0, 0.0, 0.0, 1.0);

#[test]
fn a_spans_background_draws_in_a_text_of_a_plain_style() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping span backgrounds: no adapter");
        return;
    };
    let text = AnnotatedString::builder()
        .append("plain ")
        .push_style(SpanStyle {
            background: Some(MARKED),
            ..SpanStyle::default()
        })
        .append("marked")
        .pop()
        .to_annotated_string();
    let style = SpanStyle {
        color: Some(Color::BLACK),
        font_size: TextUnit::Sp(18.0),
        ..SpanStyle::default()
    };
    let node = support::with_layout(TextPrimitiveNode::new(
        cranpose_render_common::graph::TextPrimitiveSpec {
            node_id: NodeId(89_301),
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 140.0,
                height: 40.0,
            },
            render_text: std::sync::Arc::clone(text.render_string()),
            text_style: cranpose_ui::text::SharedTextStyle::new(TextStyle::from_span_style(style)),
            font_size: 18.0,
            overflow: TextLayoutOptions::default().overflow,
            clip: None,
            paint: Default::default(),
            layout: Default::default(),
        },
    ));
    let frame = support::capture_text_on_white(
        &mut renderer,
        &node,
        ((WIDTH, HEIGHT), (WIDTH, HEIGHT)),
        1.0,
    );
    let marked = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60)
        .count();
    assert!(
        marked > 100,
        "the marked span's background covers {marked} pixels"
    );
}
