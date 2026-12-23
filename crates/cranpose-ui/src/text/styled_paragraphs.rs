use std::sync::Arc;

use cranpose_text::{FontFamilyResolver, LayoutInput, ParagraphStack, StackedParagraph, TextAlign};

use super::{
    AnnotatedString, TextStyle,
    layout_input::{ParagraphSpans, SharedLengths, TextUnits, engine_text},
    text_frame::TextFrame,
};

// What the layouter lays a text out from.
pub(super) enum TextInput<'a> {
    // A text of one paragraph style with no placeholders.
    Whole(&'a LayoutInput<'a>),
    Paragraphs(&'a ParagraphStack<'a>),
}

// A text split into the paragraphs its paragraph styles make: one for a text
// with none.
pub(super) struct StyledParagraphs {
    paragraphs: Vec<StyledParagraph>,
    // Where the style of the whole text aligns the lines.
    align: TextAlign,
}

// One paragraph's text, the style of the whole text with the paragraph's own
// merged over, and where its own aligns its lines.
struct StyledParagraph {
    text: AnnotatedString,
    style: TextStyle,
    align: TextAlign,
}

impl StyledParagraphs {
    // The paragraphs of `text` in `style`.
    pub(super) fn of(text: &AnnotatedString, style: &TextStyle) -> Self {
        let paragraphs = text
            .normalized_paragraph_styles()
            .into_iter()
            .map(|paragraph| StyledParagraph {
                text: AnnotatedString::from(Arc::new(
                    text.render_string().subsequence(paragraph.range),
                )),
                style: TextStyle {
                    span_style: style.span_style.clone(),
                    paragraph_style: style.paragraph_style.merge(&paragraph.item),
                },
                align: paragraph.item.text_align,
            })
            .collect();
        Self {
            paragraphs,
            align: style.paragraph_style.text_align,
        }
    }

    // Runs `lay_out` with the paragraphs as the engine takes them, in
    // `frame`, with sizes in `units`, the lengths that all share and the
    // typefaces of `fonts`.
    pub(super) fn with_stack<R>(
        &self,
        (frame, units, shared): (TextFrame, TextUnits, SharedLengths),
        fonts: &FontFamilyResolver,
        lay_out: impl FnOnce(&ParagraphStack<'_>) -> R,
    ) -> R {
        let measured: Vec<_> = self
            .paragraphs
            .iter()
            .map(|paragraph| ParagraphSpans::new(&paragraph.text, &paragraph.style, units))
            .collect();
        let shown: Vec<_> = measured
            .iter()
            .zip(&self.paragraphs)
            .map(|(spans, StyledParagraph { text, .. })| {
                let placeholders = text.placeholders().iter();
                let boxes: Vec<_> = placeholders
                    .filter_map(|held| spans.placeholder_box(held))
                    .collect();
                (engine_text(text), spans.spans(fonts), boxes)
            })
            .collect();
        let paragraphs: Vec<_> = self
            .paragraphs
            .iter()
            .zip(measured.iter().zip(&shown))
            .map(
                |(paragraph, (measured, (text, spans, boxes)))| StackedParagraph {
                    input: measured.input((text, &paragraph.style), (spans, boxes), frame, shared),
                    align: paragraph.align,
                },
            )
            .collect();
        lay_out(&ParagraphStack {
            paragraphs: &paragraphs,
            align: self.align,
        })
    }
}
