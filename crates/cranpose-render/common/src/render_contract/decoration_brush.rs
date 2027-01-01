//! The shared case for the lines under and through a text with a gradient.

use cranpose_core::NodeId;
use cranpose_ui::{
    TextOverflow, TextStyle,
    text::{ParagraphStyle, SpanStyle, TextAlign, TextDecoration, TextUnit},
};
use cranpose_ui_graphics::{Brush, Color, Point, Rect};

use super::{RenderFixture, build_fixture};
use crate::{
    graph::{PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode, TextPrimitiveNode},
    image_compare::sample_pixel,
};

const WIDTH: u32 = 220;
const HEIGHT: u32 = 130;
const TEXT_WIDTH: f32 = 200.0;
const TEXT_AT: Point = Point { x: 10.0, y: 6.0 };
// Where the gradient ends, from the corner of the text.
const END: Point = Point { x: 180.0, y: 90.0 };

pub(super) fn gradient_decorations_fixture() -> RenderFixture {
    let brush = Brush::linear_gradient_range(vec![Color::RED, Color::BLUE], Point::ZERO, END);
    let text_style = TextStyle {
        span_style: SpanStyle {
            brush: Some(brush),
            font_size: TextUnit::Sp(40.0),
            text_decoration: Some(TextDecoration::UNDERLINE.combine(TextDecoration::LINE_THROUGH)),
            ..Default::default()
        },
        paragraph_style: ParagraphStyle {
            text_align: TextAlign::Center,
            ..Default::default()
        },
    };
    // Both lines start beside the corner of the layout.
    let text = cranpose_ui::text::shared_plain_annotated_string("o o o\no o");
    let prepared = cranpose_ui::text::prepare_text_layout(
        &text,
        &text_style,
        Default::default(),
        Some(TEXT_WIDTH),
    );
    let node = TextPrimitiveNode::new(crate::graph::TextPrimitiveSpec {
        node_id: NodeId(3),
        rect: Rect {
            x: TEXT_AT.x,
            y: TEXT_AT.y,
            width: prepared.layout.width(),
            height: prepared.layout.height(),
        },
        render_text: prepared.render_text(),
        layout: prepared.layout.clone(),
        text_style: cranpose_ui::text::SharedTextStyle::new(text_style),
        font_size: 40.0,
        overflow: TextOverflow::Clip,
        clip: None,
        paint: Default::default(),
    });
    let text = RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Text(Box::new(node)),
    });
    build_fixture(WIDTH, HEIGHT, vec![text])
}

// How far along the gradient the centre of a pixel lies.
fn share_at(x: u32, y: u32) -> f32 {
    let (x, y) = (x as f32 + 0.5 - TEXT_AT.x, y as f32 + 0.5 - TEXT_AT.y);
    ((x * END.x + y * END.y) / (END.x * END.x + END.y * END.y)).clamp(0.0, 1.0)
}

pub(super) fn assert_gradient_decorations_frame(pixels: &[u8], width: u32, height: u32) {
    assert_eq!((width, height), (WIDTH, HEIGHT), "the picture's size");
    // The pixels that the ink covers whole: red and blue make one full channel.
    let covered = |x: u32, y: u32| {
        let [red, green, blue, _] = sample_pixel(pixels, WIDTH, x, y);
        (green < 4 && u32::from(red) + u32::from(blue) > 250).then(|| f32::from(blue) / 255.0)
    };
    let mut unbroken_rows = 0;
    for y in 0..HEIGHT {
        let mut run = 0;
        let mut longest = 0;
        for x in 0..WIDTH {
            let Some(blue) = covered(x, y) else {
                run = 0;
                continue;
            };
            run += 1;
            longest = longest.max(run);
            let expected = share_at(x, y);
            assert!(
                (blue - expected).abs() < 0.03,
                "the pixel {x}, {y} shows {blue} of the gradient, not {expected}"
            );
        }
        unbroken_rows += u32::from(longest > 50);
    }
    assert!(
        unbroken_rows >= 4,
        "two lines of text have {unbroken_rows} rows of an underline or a line through"
    );
}
