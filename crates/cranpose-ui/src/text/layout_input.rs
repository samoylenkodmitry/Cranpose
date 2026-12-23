use std::{borrow::Cow, ops::Range};

use cranpose_text::{
    AdvanceRounding, FontFamily, FontFamilyResolver, FontFeatureSettings, FontRequest, FontStyle,
    FontWeight, LayoutInput, ParagraphLengths, Placeholder, PlaceholderBox, RangeStyle,
    ShapingSpan,
};
use cranpose_ui_graphics::{DEFAULT_FONT_SIZE, whole};
use smallvec::SmallVec;

use super::{AnnotatedString, SpanStyle, TextMotion, TextStyle, TextUnit, text_frame::TextFrame};
use crate::density::Density;

// How a text's sizes become pixels: the density and its font scale, and a
// factor every text size is multiplied by, which auto-size searches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextUnits {
    pub(crate) density: Density,
    pub(crate) factor: f32,
}

impl TextUnits {
    // A size in sp, in pixels.
    fn sp(self, sp: f32) -> f32 {
        self.density.font_scale_curve().sp_to_dp(sp) * self.factor
    }
}

// The lengths by which the whole of a text lays out, whatever the styles of its
// paragraphs say.
#[derive(Clone, Copy)]
pub(crate) struct SharedLengths {
    // How the advances of still text round.
    pub(crate) still: AdvanceRounding,
    // The least height of the text.
    pub(crate) min_height: f32,
}

// The paragraph of a text in a style as the engine takes it: its spans,
// span styles merged over the style's, with sizes in pixels, and the
// paragraph's lengths. Stretches that differ only in what does not change
// shaping, such as color, are one span.
pub(crate) struct ParagraphSpans<'a> {
    // Most text is one stretch, which this holds without allocating or
    // moving room for more.
    stretches: SmallVec<[Stretch<'a>; 1]>,
    units: TextUnits,
    // The paragraph's line height, indents and device pixel grid.
    pub(crate) lengths: ParagraphLengths,
}

// A stretch of text with the settings it shapes with.
struct Stretch<'a> {
    text: Range<usize>,
    style: ShapingStyle<'a>,
}

// The settings a stretch of text shapes with: its span styles over the text
// style's, the size in pixels.
#[derive(Clone, Copy, PartialEq)]
struct ShapingStyle<'a> {
    family: &'a FontFamily,
    weight: FontWeight,
    style: FontStyle,
    size: f32,
    letter_spacing: TextUnit,
    features: Option<&'a FontFeatureSettings>,
    language: Option<&'a str>,
    baseline_shift: f32,
}

impl<'a> ShapingStyle<'a> {
    // The settings of `span` over these.
    fn over(mut self, span: &'a SpanStyle, units: TextUnits) -> Self {
        if let Some(family) = &span.font_family {
            self.family = family;
        }
        if let Some(weight) = span.font_weight {
            self.weight = weight;
        }
        if let Some(style) = span.font_style {
            self.style = style;
        }
        self.size = match span.font_size {
            TextUnit::Sp(sp) if sp.is_finite() && sp > 0.0 => units.sp(sp),
            TextUnit::Em(em) if em.is_finite() && em > 0.0 => em * self.size,
            _ => self.size,
        };
        if span.letter_spacing != TextUnit::Unspecified {
            self.letter_spacing = span.letter_spacing;
        }
        if let Some(settings) = &span.font_feature_settings {
            self.features = Some(settings);
        }
        if let Some(locales) = &span.locale_list {
            self.language = locales.locales().first().map(String::as_str);
        }
        if let Some(shift) = span.baseline_shift.filter(|shift| shift.is_specified()) {
            self.baseline_shift = shift.0;
        }
        self
    }
}

impl<'a> ParagraphSpans<'a> {
    // The spans of `text` in `style` with sizes in `units`.
    pub(crate) fn new(text: &'a AnnotatedString, style: &'a TextStyle, units: TextUnits) -> Self {
        let size = units.sp(style.resolve_font_size(DEFAULT_FONT_SIZE));
        let base = ShapingStyle {
            family: &FontFamily::Default,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            size,
            letter_spacing: TextUnit::Unspecified,
            features: None,
            language: None,
            baseline_shift: 0.0,
        }
        .over(&style.span_style, units);
        // The style's own size is its resolved size, `Em` against 14 sp.
        let base = ShapingStyle { size, ..base };
        let stretches = stretches(text, base, units);
        let paragraph = &style.paragraph_style;
        let indent = paragraph.text_indent.unwrap_or_default();
        let length = |unit: TextUnit| match unit {
            TextUnit::Sp(sp) if sp.is_finite() => Some(units.sp(sp)),
            TextUnit::Em(em) if em.is_finite() => Some(em * size),
            _ => None,
        };
        let lengths = ParagraphLengths {
            line_height: length(paragraph.line_height),
            first_line_indent: length(indent.first_line).unwrap_or(0.0),
            rest_line_indent: length(indent.rest_line).unwrap_or(0.0),
            min_height: 0.0,
            grid: units.density.density(),
            advances: AdvanceRounding::None,
        };
        Self {
            stretches,
            units,
            lengths,
        }
    }

    // The input that lays `text`, as `engine_text` gives it, out in its
    // style: `spans`, these with their typefaces, and `placeholders` in
    // `frame`, by the lengths that the whole text shares.
    pub(crate) fn input<'b>(
        &self,
        (text, style): (&'b str, &'b TextStyle),
        (spans, placeholders): (&'b [ShapingSpan<'b>], &'b [PlaceholderBox]),
        frame: TextFrame,
        shared: SharedLengths,
    ) -> LayoutInput<'b> {
        LayoutInput {
            text,
            spans,
            placeholders,
            paragraph: &style.paragraph_style,
            lengths: ParagraphLengths {
                advances: match style.paragraph_style.text_motion {
                    Some(TextMotion::Animated) => AdvanceRounding::None,
                    Some(TextMotion::Static) | None => shared.still,
                },
                min_height: shared.min_height,
                ..self.lengths
            },
            min_width: frame.min_width,
            max_width: frame.max_width,
            options: frame.options,
        }
    }

    // The spans, with the typefaces of `resolver` setting their baseline
    // shifts.
    pub(crate) fn spans(&self, resolver: &FontFamilyResolver) -> SmallVec<[ShapingSpan<'_>; 1]> {
        self.stretches
            .iter()
            .map(|stretch| {
                let style = &stretch.style;
                let font = FontRequest {
                    family: style.family,
                    weight: style.weight,
                    style: style.style,
                };
                ShapingSpan {
                    range: stretch.text.clone(),
                    font,
                    size: style.size,
                    features: style.features.map_or(&[], FontFeatureSettings::features),
                    language: style.language,
                    letter_spacing: match style.letter_spacing {
                        TextUnit::Sp(sp) if sp.is_finite() => Some(self.units.sp(sp)),
                        TextUnit::Em(em) if em.is_finite() => Some(em * style.size),
                        _ => None,
                    },
                    baseline_shift: self.baseline_shift(resolver, font, style),
                }
            })
            .collect()
    }

    // The room of `held`, a placeholder of the text, in pixels: as wide as the
    // whole device pixels it takes. `None` inside another placeholder.
    pub(crate) fn placeholder_box(&self, held: &RangeStyle<Placeholder>) -> Option<PlaceholderBox> {
        let span = self
            .stretches
            .iter()
            .position(|stretch| stretch.text == held.range)?;
        let size = self.stretches[span].style.size;
        let length = |unit: TextUnit| match unit {
            TextUnit::Sp(sp) if sp.is_finite() => self.units.sp(sp).max(0.0),
            TextUnit::Em(em) if em.is_finite() => (em * size).max(0.0),
            _ => 0.0,
        };
        let grid = self.lengths.grid;
        Some(PlaceholderBox {
            span,
            width: whole::ceil(length(held.item.width) * grid) / grid,
            height: length(held.item.height),
            align: held.item.placeholder_vertical_align,
        })
    }

    // How far above the line's baseline a stretch's baseline sits, in
    // pixels: Compose's `BaselineShiftSpan`, the shift times the ascent of
    // the font the stretch asks for, cut to whole device pixels.
    fn baseline_shift(
        &self,
        resolver: &FontFamilyResolver,
        font: FontRequest<'_>,
        stretch: &ShapingStyle<'_>,
    ) -> f32 {
        // No shift, or none a number states.
        if !stretch.baseline_shift.is_normal() {
            return 0.0;
        }
        let Some(typeface) = resolver.resolve(font) else {
            return 0.0;
        };
        let grid = self.lengths.grid;
        let ascent =
            typeface.line_metrics().ascent * stretch.size / f32::from(typeface.units_per_em());
        (ascent * stretch.baseline_shift * grid).trunc() / grid
    }
}

// The text of `text` as the engine takes it: with the object replacement
// character in place of the alternate text of each placeholder. The control
// characters after it keep the offsets, as they join what they follow.
pub(crate) fn engine_text(text: &AnnotatedString) -> Cow<'_, str> {
    if text.placeholders().is_empty() {
        Cow::Borrowed(text.text())
    } else {
        Cow::Owned(replaced_text(text))
    }
}

#[inline(never)]
fn replaced_text(text: &AnnotatedString) -> String {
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

// The stretches of `text` between its span boundaries with the settings
// each shapes with, adjacent stretches with the same settings joined.
fn stretches<'a>(
    text: &'a AnnotatedString,
    base: ShapingStyle<'a>,
    units: TextUnits,
) -> SmallVec<[Stretch<'a>; 1]> {
    if text.span_styles().is_empty() && text.placeholders().is_empty() {
        return SmallVec::from_buf([Stretch {
            text: 0..text.text().len(),
            style: base,
        }]);
    }
    spanned_stretches(text, base, units)
}

// `stretches` of a text with span styles or placeholders. Out of line, as
// most text has none.
#[inline(never)]
fn spanned_stretches<'a>(
    text: &'a AnnotatedString,
    base: ShapingStyle<'a>,
    units: TextUnits,
) -> SmallVec<[Stretch<'a>; 1]> {
    let stretch = |text: Range<usize>, style: ShapingStyle<'a>| Stretch { text, style };
    let mut boundaries = text.span_boundaries();
    let placeholders = text.placeholders();
    if !placeholders.is_empty() {
        let edges = placeholders.iter().map(|placeholder| &placeholder.range);
        // A placeholder is one stretch, whatever spans end inside it.
        boundaries.retain(|edge| {
            let mut inside = edges.clone().filter(|range| range.start < *edge);
            inside.all(|range| range.end <= *edge)
        });
        boundaries.extend(edges.flat_map(|range| [range.start, range.end]));
        boundaries.sort_unstable();
        boundaries.dedup();
    }
    let mut stretches: SmallVec<[Stretch<'a>; 1]> =
        SmallVec::with_capacity(boundaries.len().saturating_sub(1));
    let mut after_placeholder = false;
    for edges in boundaries.windows(2) {
        let range = edges[0]..edges[1];
        let style = text
            .span_styles()
            .iter()
            .filter(|span| span.range.start <= range.start && range.end <= span.range.end)
            .fold(base, |style, span| style.over(&span.item, units));
        let apart = std::mem::replace(
            &mut after_placeholder,
            placeholders.iter().any(|held| held.range == range),
        );
        match stretches.last_mut() {
            Some(last) if last.style == style && !apart && !after_placeholder => {
                last.text.end = range.end;
            }
            _ => stretches.push(stretch(range, style)),
        }
    }
    if stretches.is_empty() {
        stretches.push(stretch(0..0, base));
    }
    stretches
}
