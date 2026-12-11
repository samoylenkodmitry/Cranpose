// A span's background draws behind its glyphs, also in a text whose own
// style paints nothing but its glyphs.

use cranpose_core::NodeId;
use cranpose_render_common::graph::{
    PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode, TextPrimitiveNode,
};
use cranpose_ui::{
    TextLayoutOptions,
    text::{AnnotatedString, SpanStyle, TextStyle, TextUnit},
};
use cranpose_ui_graphics::{Color, Rect};
use support::{page_graph, solid_rect};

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
    let node = support::with_layout(TextPrimitiveNode {
        node_id: NodeId(89_301),
        rect: Rect {
            x: 10.0,
            y: 10.0,
            width: 140.0,
            height: 40.0,
        },
        render_text: std::sync::Arc::clone(text.render_string()),
        text_style: std::sync::Arc::new(TextStyle::from_span_style(style)),
        font_size: 18.0,
        overflow: TextLayoutOptions::default().overflow,
        clip: None,
        paint: Default::default(),
        layout: Default::default(),
    });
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
                node: PrimitiveNode::Text(Box::new(node)),
            }),
        ],
    );
    let frame = support::capture_settled(&mut renderer, |renderer| {
        support::capture_graph_with_scale(renderer, &graph, WIDTH, HEIGHT, 1.0)
    });
    let marked = frame
        .pixels
        .chunks_exact(4)
        .filter(|pixel| pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60)
        .count();
    assert!(
        marked > 100,
        "the marked span's background covers {marked} pixels"
    );
}
