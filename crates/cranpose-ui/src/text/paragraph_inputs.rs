use cranpose_text::{FontFamilyResolver, LayoutInput};

use super::{
    AnnotatedString, TextStyle,
    layout_input::{ParagraphSpans, SharedLengths, TextUnits},
    text_frame::TextFrame,
};

// Gives the input that lays a text out in a style as one paragraph, whatever
// paragraph styles the text holds: with room for its placeholders, in `frame`,
// with sizes in `units` and the typefaces of `fonts`.
pub(super) fn paragraph_inputs(
    frame: TextFrame,
    (units, shared): (TextUnits, SharedLengths),
    fonts: &FontFamilyResolver,
) -> impl Fn(&AnnotatedString, &TextStyle, &mut dyn FnMut(&LayoutInput<'_>)) {
    move |text, style, lay_out| {
        let paragraph = ParagraphSpans::new(text, style, units);
        let placeholders = text.placeholders().iter();
        let boxes: Vec<_> = placeholders
            .filter_map(|held| paragraph.placeholder_box(held))
            .collect();
        let shown = (&*engine_text(text), style);
        let spans = paragraph.spans(fonts);
        lay_out(&paragraph.input(shown, (&spans, &boxes), frame, shared));
    }
}

// The text of `text` as the engine takes it: with the object replacement
// character in place of the alternate text of each placeholder. The control
// characters after it keep the offsets, as they join what they follow.
fn engine_text(text: &AnnotatedString) -> String {
    const REPLACEMENT: char = '\u{fffc}';
    let mut replaced = String::with_capacity(text.len());
    let mut copied = 0;
    for placeholder in text.placeholders() {
        let range = &placeholder.range;
        replaced.push_str(text.text().get(copied..range.start).unwrap_or_default());
        if range.len() >= REPLACEMENT.len_utf8() {
            replaced.push(REPLACEMENT);
        }
        replaced.extend(std::iter::repeat_n(
            '\u{1}',
            range.end.saturating_sub(replaced.len()),
        ));
        copied = range.end;
    }
    replaced.push_str(text.text().get(copied..).unwrap_or_default());
    replaced
}
