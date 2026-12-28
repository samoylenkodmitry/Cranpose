use cranpose_text::{
    AdvanceRounding, FontFamily, FontRequest, FontStyle, FontWeight, RenderString,
    ShortPlainAsciiRequest, TextMotion, TextUnit,
};
use cranpose_ui_graphics::DEFAULT_FONT_SIZE;

use super::{layout_input::TextUnits, style::TextStyle, text_frame::TextFrame};

// Builds a `ShortPlainAsciiRequest` when `text`, `style`, and `frame` qualify
// for `TextLayouter::try_layout_short_plain_ascii`, skipping `ParagraphSpans`.
pub(super) fn try_request<'a>(
    text: &'a RenderString,
    style: &'a TextStyle,
    frame: TextFrame,
    units: TextUnits,
    static_advances: AdvanceRounding,
) -> Option<ShortPlainAsciiRequest<'a>> {
    if !text.span_styles().is_empty() || frame.options.min_lines > 1 {
        return None;
    }
    let raw = text.text();
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 || bytes[bytes.len() - 1] == b' ' {
        return None;
    }
    let span = &style.span_style;
    let paragraph = &style.paragraph_style;
    if span.letter_spacing != TextUnit::Unspecified
        || span.font_feature_settings.is_some()
        || span.locale_list.is_some()
        || span.baseline_shift.is_some()
        || paragraph.text_indent.is_some()
    {
        return None;
    }
    let size = units.sp(style.resolve_font_size(DEFAULT_FONT_SIZE));
    let line_height = match paragraph.line_height {
        TextUnit::Sp(sp) if sp.is_finite() => Some(units.sp(sp)),
        TextUnit::Em(em) if em.is_finite() => Some(em * size),
        _ => None,
    };
    let advances = match paragraph.text_motion {
        Some(TextMotion::Animated) => AdvanceRounding::None,
        Some(TextMotion::Static) | None => static_advances,
    };
    Some(ShortPlainAsciiRequest {
        text: raw,
        font: FontRequest {
            family: span.font_family.as_ref().unwrap_or(&FontFamily::Default),
            weight: span.font_weight.unwrap_or(FontWeight::NORMAL),
            style: span.font_style.unwrap_or(FontStyle::Normal),
        },
        size,
        paragraph,
        line_height,
        grid: units.density.density(),
        advances,
        min_width: frame.min_width,
        max_width: frame.max_width,
        options: frame.options,
    })
}
