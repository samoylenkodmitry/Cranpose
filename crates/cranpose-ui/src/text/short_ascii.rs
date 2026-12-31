use std::cell::RefCell;

use cranpose_text::{
    AdvanceRounding, FontFamily, FontFamilyResolver, FontRequest, FontStyle, FontWeight,
    RenderString, ShortPlainAsciiRequest, TextLayout, TextLayoutBody, TextLayouter, TextMotion,
    TextUnit,
};
use cranpose_ui_graphics::{DEFAULT_FONT_SIZE, float::is_finite_positive};

use super::{layout_input::TextUnits, style::TextStyle, text_frame::TextFrame};

#[inline]
fn plain_font_size_sp(unit: TextUnit) -> f32 {
    match unit {
        TextUnit::Sp(value) if is_finite_positive(value) => value,
        TextUnit::Em(value) if is_finite_positive(value) => value * DEFAULT_FONT_SIZE,
        _ => DEFAULT_FONT_SIZE,
    }
}

#[inline]
fn plain_line_height(unit: TextUnit, units: TextUnits, size: f32) -> Option<f32> {
    match unit {
        TextUnit::Sp(sp) if sp.is_finite() => Some(units.sp(sp)),
        TextUnit::Em(em) if em.is_finite() => Some(em * size),
        _ => None,
    }
}

// Runs `f` with a stack-allocated `ShortPlainAsciiRequest` when `text`, `style`,
// and `frame` qualify for `TextLayouter::try_layout_short_plain_ascii`, skipping
// `ParagraphSpans` and avoiding an `Option<ShortPlainAsciiRequest>` sret copy.
#[inline]
pub(super) fn with_request<R>(
    text: &RenderString,
    style: &TextStyle,
    frame: TextFrame,
    units: TextUnits,
    static_advances: AdvanceRounding,
    f: impl FnOnce(&ShortPlainAsciiRequest<'_>) -> Option<R>,
) -> Option<R> {
    if (!text.is_plain_text() && !text.span_styles().is_empty()) || frame.options.min_lines > 1 {
        return None;
    }
    let raw = text.text();
    let bytes = raw.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 || bytes[bytes.len() - 1] == b' ' {
        return None;
    }
    let span = &style.span_style;
    let paragraph = &style.paragraph_style;
    if !matches!(span.letter_spacing, TextUnit::Unspecified)
        || span.font_feature_settings.is_some()
        || span.locale_list.is_some()
        || span.baseline_shift.is_some()
        || paragraph.text_indent.is_some()
    {
        return None;
    }
    let size = units.sp(plain_font_size_sp(span.font_size));
    let line_height = plain_line_height(paragraph.line_height, units, size);
    let advances = match paragraph.text_motion {
        Some(TextMotion::Animated) => AdvanceRounding::None,
        Some(TextMotion::Static) | None => static_advances,
    };
    let req = ShortPlainAsciiRequest {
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
    };
    f(&req)
}

#[inline]
pub(super) fn try_layout_compact(
    layouter: &RefCell<TextLayouter>,
    fonts: &RefCell<FontFamilyResolver>,
    (text, style): (&RenderString, &TextStyle),
    frame: TextFrame,
    (units, static_advances): (TextUnits, AdvanceRounding),
) -> Option<(f32, TextLayoutBody)> {
    with_request(text, style, frame, units, static_advances, |req| {
        let fonts = fonts.borrow();
        layouter
            .borrow_mut()
            .try_layout_short_plain_ascii_body(req, &fonts)
    })
}

#[inline]
pub(super) fn try_layout_new(
    layouter: &RefCell<TextLayouter>,
    fonts: &RefCell<FontFamilyResolver>,
    (text, style): (&RenderString, &TextStyle),
    frame: TextFrame,
    (units, static_advances): (TextUnits, AdvanceRounding),
) -> Option<TextLayout> {
    with_request(text, style, frame, units, static_advances, |req| {
        let fonts = fonts.borrow();
        layouter
            .borrow_mut()
            .try_layout_short_plain_ascii(req, &fonts)
    })
}

#[inline]
pub(super) fn try_layout_into(
    layouter: &RefCell<TextLayouter>,
    fonts: &RefCell<FontFamilyResolver>,
    (text, style): (&RenderString, &TextStyle),
    frame: TextFrame,
    (units, static_advances): (TextUnits, AdvanceRounding),
    layout: &mut TextLayout,
) -> bool {
    with_request(text, style, frame, units, static_advances, |req| {
        let fonts = fonts.borrow();
        layouter
            .borrow_mut()
            .try_layout_short_plain_ascii_into(req, &fonts, layout)
            .then_some(())
    })
    .is_some()
}
