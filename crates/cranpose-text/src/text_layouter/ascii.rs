use super::{BidiLevel, FontFamilyResolver, LayoutInput, Script, TextItem, TextLayouter};
use crate::paragraph::TextDirection;

#[inline]
fn is_printable_ascii(bytes: &[u8]) -> bool {
    const HIGH_BITS: u64 = 0x8080_8080_8080_8080;
    const MIN_PRINT: u64 = 0x2020_2020_2020_2020;
    const MAX_SHIFT: u64 = 0x0101_0101_0101_0101;
    let (chunks, tail) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let word = u64::from_ne_bytes(chunk);
        let out_of_range = word | word.wrapping_sub(MIN_PRINT) | word.wrapping_add(MAX_SHIFT);
        if (out_of_range & HIGH_BITS) != 0 {
            return false;
        }
    }
    tail.iter().all(|&byte| (b' '..=b'~').contains(&byte))
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "single-run ASCII fast path lives in its own submodule"
)]
impl TextLayouter {
    // Resolves a single LTR printable ASCII item with one primary typeface,
    // skipping multi-pass itemization/bidi scans when applicable.
    pub(super) fn plain_ascii_item<'r>(
        input: &LayoutInput<'_>,
        resolver: &'r FontFamilyResolver,
    ) -> Option<TextItem<'r>> {
        if input.placeholders.is_some() || input.text.is_empty() {
            return None;
        }
        let [span] = input.spans else {
            return None;
        };
        if span.range.start != 0
            || span.range.end != input.text.len()
            || input.paragraph.text_direction == TextDirection::Rtl
            || !is_printable_ascii(input.text.as_bytes())
        {
            return None;
        }
        let script = crate::script::ascii_script(input.text);
        if input.paragraph.text_direction == TextDirection::ContentOrRtl && script != Script::LATIN
        {
            return None;
        }
        let typeface = resolver.single_plain_typeface(input.text, span.font)?;
        Some(TextItem {
            range: 0..input.text.len(),
            level: BidiLevel::LTR,
            paragraph_level: BidiLevel::LTR,
            script,
            typeface,
            span: 0,
        })
    }
}
