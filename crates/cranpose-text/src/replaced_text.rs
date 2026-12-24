use std::iter::repeat_n;

use cranpose_ui_graphics::whole;

use crate::{
    annotated_string::RangeStyle, layout_input::LayoutInput,
    paragraph_placeholders::ParagraphPlaceholders, placeholder::Placeholder,
    placeholder_box::PlaceholderBox, shaping_span::ShapingSpan, unit::TextUnit,
};

// The text of a paragraph with placeholders in place of parts of it, as the
// engine lays it out.
pub(crate) struct ReplacedText<'a> {
    // The object replacement character stands for each placeholder. The
    // control characters after it keep the offsets, as they join what they
    // follow.
    text: String,
    // The spans of the paragraph, with one of its own for each placeholder.
    pub(crate) spans: Vec<ShapingSpan<'a>>,
    pub(crate) boxes: Vec<PlaceholderBox>,
}

impl<'a> ReplacedText<'a> {
    // The text of `input` with `placeholders`, in text order, whose sizes in sp
    // `sp` gives in pixels. One that starts inside another takes no room.
    pub(crate) fn new(
        input: &LayoutInput<'a>,
        placeholders: &[RangeStyle<Placeholder>],
        sp: &dyn Fn(f32) -> f32,
    ) -> Self {
        const REPLACEMENT: char = '\u{fffc}';
        let mut replaced = Self {
            text: String::with_capacity(input.text.len()),
            spans: Vec::with_capacity(input.spans.len() + 2 * placeholders.len()),
            boxes: Vec::with_capacity(placeholders.len()),
        };
        for held in placeholders {
            let range = &held.range;
            if range.is_empty() || range.start < replaced.text.len() {
                continue;
            }
            replaced.keep_up_to(range.start, input);
            let Some(around) = input
                .spans
                .iter()
                .find(|span| span.range.contains(&range.start))
            else {
                break;
            };
            let room = |size| pixels(size, around.size, sp);
            let grid = input.lengths.grid;
            replaced.boxes.push(PlaceholderBox {
                span: replaced.spans.len(),
                width: whole::ceil(room(held.item.width) * grid) / grid,
                height: room(held.item.height),
                align: held.item.placeholder_vertical_align,
            });
            replaced.spans.push(ShapingSpan {
                range: range.clone(),
                ..around.clone()
            });
            if range.len() >= REPLACEMENT.len_utf8() {
                replaced.text.push(REPLACEMENT);
            }
            let rest = range.end - replaced.text.len();
            replaced.text.extend(repeat_n('\u{1}', rest));
        }
        replaced.keep_up_to(input.text.len(), input);
        replaced
    }

    // Takes the text of `input` and its spans as they are up to `end`.
    fn keep_up_to(&mut self, end: usize, input: &LayoutInput<'a>) {
        let kept = self.text.len()..end;
        self.text
            .push_str(input.text.get(kept.clone()).unwrap_or_default());
        self.spans.extend(input.spans.iter().filter_map(|span| {
            let range = span.range.start.max(kept.start)..span.range.end.min(kept.end);
            (!range.is_empty()).then(|| ShapingSpan {
                range,
                ..span.clone()
            })
        }));
    }

    // Lays the text out with `lay_out` as `input` asks.
    pub(crate) fn lay_out(
        &self,
        input: &LayoutInput<'_>,
        lay_out: &mut dyn FnMut(&LayoutInput<'_>),
    ) {
        lay_out(&LayoutInput {
            text: &self.text,
            spans: &self.spans,
            placeholders: Some(ParagraphPlaceholders::new(&self.boxes)),
            ..input.clone()
        });
    }
}

// `length` in pixels in text of `size`, where `sp` gives a size in sp.
fn pixels(length: TextUnit, size: f32, sp: &dyn Fn(f32) -> f32) -> f32 {
    match length {
        TextUnit::Sp(length) if length.is_finite() => sp(length).max(0.0),
        TextUnit::Em(length) if length.is_finite() => (length * size).max(0.0),
        _ => 0.0,
    }
}
