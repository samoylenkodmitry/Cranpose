use cranpose_ui_graphics::DEFAULT_FONT_SIZE;

use super::{AnnotatedString, SharedTextStyle, SpanStyle, TextDrawStyle, TextStyle, TextUnit};

// `text` and `style` as a text scaled down by `factor` draws them: sizes,
// shadows and strokes `factor` of what they say, as its glyphs are. A text
// whose spans scale nothing keeps its own string.
pub(super) fn scaled_drawing(
    text: &AnnotatedString,
    style: &TextStyle,
    factor: f32,
) -> (AnnotatedString, SharedTextStyle) {
    let mut scaled_style = style.clone();
    scaled_style.span_style.font_size =
        TextUnit::Sp(style.resolve_font_size(DEFAULT_FONT_SIZE) * factor);
    scale_span_drawing(&mut scaled_style.span_style, factor);
    let text = if text.span_styles().is_empty() {
        text.clone()
    } else {
        text.map_span_styles(|span| {
            if let TextUnit::Sp(size) = span.font_size {
                span.font_size = TextUnit::Sp(size * factor);
            }
            scale_span_drawing(span, factor);
        })
    };
    (text, scaled_style.into())
}

// Scales the letter spacing, shadow and stroke of `span` by `factor`.
fn scale_span_drawing(span: &mut SpanStyle, factor: f32) {
    if let TextUnit::Sp(spacing) = span.letter_spacing {
        span.letter_spacing = TextUnit::Sp(spacing * factor);
    }
    if let Some(shadow) = &mut span.shadow {
        shadow.offset.x *= factor;
        shadow.offset.y *= factor;
        shadow.blur_radius *= factor;
    }
    if let Some(TextDrawStyle::Stroke { width }) = &mut span.draw_style {
        *width *= factor;
    }
}
