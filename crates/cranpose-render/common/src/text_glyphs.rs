//! The glyphs of a laid-out text placed on a renderer's pixels, each with
//! the paint of the span it draws.

use std::ops::Range;

use cranpose_text::{FontHinting, FontSynthesis, GlyphId, TextLayout, Typeface};
use cranpose_ui::{
    Brush, Color,
    text::{
        FontStyle, FontWeight, RangeStyle, RenderString, Shadow, SpanBoundaries, SpanStyle,
        TextDrawStyle, TextStyle,
    },
};
use cranpose_ui_graphics::whole;
use smallvec::SmallVec;

use crate::{
    glyph_mask::{GlyphMaskKey, GlyphRaster},
    layer_paint::LayerPaint,
    text_raster::TextRasterRequest,
};

/// A text and the styles of its ranges.
#[derive(Clone, Copy, Debug)]
pub struct StyledTextRef<'a> {
    /// The text.
    pub text: &'a str,
    /// Styles of byte ranges of `text`.
    pub span_styles: &'a [RangeStyle<SpanStyle>],
}

impl StyledTextRef<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    // The offsets where a span starts or ends, with the text's ends.
    fn span_boundaries(&self) -> SpanBoundaries {
        let mut boundaries: SpanBoundaries = smallvec::smallvec![0, self.text.len()];
        for span in self.span_styles {
            boundaries.push(span.range.start);
            boundaries.push(span.range.end);
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        boundaries.retain(|at| *at <= self.text.len() && self.text.is_char_boundary(*at));
        boundaries
    }
}

impl<'a> From<&'a str> for StyledTextRef<'a> {
    fn from(text: &'a str) -> Self {
        Self {
            text,
            span_styles: &[],
        }
    }
}

impl<'a> From<&'a cranpose_ui::text::AnnotatedString> for StyledTextRef<'a> {
    fn from(text: &'a cranpose_ui::text::AnnotatedString) -> Self {
        Self {
            text: text.text(),
            span_styles: text.span_styles(),
        }
    }
}

impl<'a> From<&'a RenderString> for StyledTextRef<'a> {
    fn from(text: &'a RenderString) -> Self {
        Self {
            text: text.text(),
            span_styles: text.span_styles(),
        }
    }
}

/// Calls `visit` with each stretch of `text` between its span boundaries
/// and the span styles over it merged over `style`'s, once for an empty
/// text.
pub(crate) fn visit_span_styles(
    text: StyledTextRef<'_>,
    style: &TextStyle,
    mut visit: impl FnMut(Range<usize>, &SpanStyle),
) {
    if text.span_styles.is_empty() || text.text.is_empty() {
        visit(0..text.text.len(), &style.span_style);
        return;
    }
    for edges in text.span_boundaries().windows(2) {
        let range = edges[0]..edges[1];
        let merged = text
            .span_styles
            .iter()
            .filter(|span| span.range.start <= range.start && range.end <= span.range.end)
            .fold(style.span_style.clone(), |merged, span| {
                merged.merge(&span.item)
            });
        visit(range, &merged);
    }
}

/// What a span of a text paints its glyphs with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpanPaint {
    pub(crate) brush: Brush,
    // What the brush's alpha is multiplied by.
    pub(crate) alpha: f32,
    pub(crate) shadow: Option<Shadow>,
    // The stroke width of stroked text, in layout pixels.
    pub(crate) stroke: Option<f32>,
    weight: FontWeight,
    style: FontStyle,
    synthesis: FontSynthesis,
    hinting: FontHinting,
    // The color of the text before its layer's paint, black under a gradient:
    // a color glyph draws in its opacity, and the parts of it that a font
    // leaves to the text in the color.
    #[cfg(feature = "color-glyphs")]
    pub(crate) text_color: Color,
}

impl SpanPaint {
    // The paint of a span in `style`, glyphs whose style names no color in
    // `fallback`.
    pub(crate) fn of(style: &SpanStyle, fallback: Color) -> Self {
        let (brush, alpha) = match &style.brush {
            Some(brush) => (brush.clone(), style.alpha.unwrap_or(1.0).clamp(0.0, 1.0)),
            None => (Brush::solid(style.resolve_foreground_color(fallback)), 1.0),
        };
        #[cfg(feature = "color-glyphs")]
        let text_color = match brush {
            Brush::Solid(color) => Color(color.0, color.1, color.2, color.3 * alpha),
            _ => Color(0.0, 0.0, 0.0, alpha),
        };
        Self {
            brush,
            alpha,
            shadow: style.shadow.filter(|shadow| shadow.color.3 > 0.0),
            stroke: match style.draw_style {
                Some(TextDrawStyle::Stroke { width }) if width.is_finite() && width > 0.0 => {
                    Some(width)
                }
                _ => None,
            },
            weight: style.font_weight.unwrap_or_default(),
            style: style.font_style.unwrap_or_default(),
            synthesis: style.font_synthesis.unwrap_or(FontSynthesis::All),
            hinting: FontHinting::None,
            #[cfg(feature = "color-glyphs")]
            text_color,
        }
    }

    // The paint with its brush and shadow under `layer_paint`.
    fn painted(self, layer_paint: &LayerPaint) -> Self {
        if !layer_paint.paints() {
            return self;
        }
        Self {
            brush: layer_paint.brush(self.brush),
            shadow: self
                .shadow
                .map(|shadow| Shadow {
                    color: layer_paint.color(shadow.color),
                    ..shadow
                })
                .filter(|shadow| shadow.color.3 > 0.0),
            ..self
        }
    }

    // The color of a solid paint, `None` for a gradient.
    pub(crate) fn solid_color(&self) -> Option<Color> {
        match self.brush {
            Brush::Solid(color) => Some(Color(color.0, color.1, color.2, color.3 * self.alpha)),
            _ => None,
        }
    }

    // The key of the masks that this paint draws glyphs of `typeface` with,
    // at `size` device pixels per em and `scale` device pixels a layout pixel,
    // for glyph 0: stroked, and with the bold and italic Compose synthesizes
    // for a face that lacks them.
    pub(crate) fn mask_key(&self, typeface: &Typeface, size: f32, scale: f32) -> GlyphMaskKey {
        let synthesis = typeface.synthesis(self.weight, self.style, self.synthesis);
        let raster = GlyphRaster {
            stroke: self.stroke.map(|width| width * scale),
            embolden: if synthesis.bold {
                size * fake_bold_ratio(size)
            } else {
                0.0
            },
            skew: if synthesis.italic {
                FAKE_ITALIC_SKEW
            } else {
                0.0
            },
            hinting: self.hinting,
        };
        GlyphMaskKey::of(typeface, GlyphId(0), size, raster)
    }
}

// Skia's fake italic: Android's `setTextSkewX(-0.25)`.
pub(crate) const FAKE_ITALIC_SKEW: f32 = 0.25;

// The widest Skia's fake bold strokes a glyph, as a share of its size: its
// share at 9 pixels and below.
pub(crate) const FAKE_BOLD_MAX_RATIO: f32 = 1.0 / 24.0;

// How wide Skia's fake bold strokes a glyph, as a share of its size: 1/24
// at 9 pixels to 1/32 at 36, constant past either end.
fn fake_bold_ratio(size: f32) -> f32 {
    let along = ((size - 9.0) / 27.0).clamp(0.0, 1.0);
    FAKE_BOLD_MAX_RATIO + along * (1.0 / 32.0 - FAKE_BOLD_MAX_RATIO)
}

/// The paints of a text's spans, by the text they cover.
#[derive(Default)]
pub(crate) struct SpanPaints {
    paints: SmallVec<[(Range<usize>, SpanPaint); 2]>,
}

impl SpanPaints {
    // Holds the paints of `request`'s text in its style, a span's style over
    // the text's, under the request's layer paint, their glyphs hinted as
    // `hinting` says. The caller's list fills in place: one built here would
    // move out whole, as the visit borrows it.
    pub(crate) fn fill(&mut self, request: TextRasterRequest<'_>, hinting: FontHinting) {
        let paints = &mut self.paints;
        paints.clear();
        visit_span_styles(request.text, request.style, |range, merged| {
            let mut paint =
                SpanPaint::of(merged, request.fallback_color).painted(request.layer_paint);
            paint.hinting = hinting;
            match paints.last_mut() {
                Some((last, last_paint)) if *last_paint == paint => last.end = range.end,
                _ => paints.push((range, paint)),
            }
        });
    }

    // The span of the character at `offset` and its paint.
    pub(crate) fn span_at(&self, offset: usize) -> (&Range<usize>, &SpanPaint) {
        let at = self
            .paints
            .partition_point(|(range, _)| range.end <= offset)
            .min(self.paints.len() - 1);
        let (range, paint) = &self.paints[at];
        (range, paint)
    }

    // The sole span's paint when the whole text shares one style.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn single(&self) -> Option<&SpanPaint> {
        match self.paints.as_slice() {
            [(_, paint)] => Some(paint),
            _ => None,
        }
    }

    // Whether every span paints with `test` true.
    pub(crate) fn all(&self, test: impl Fn(&SpanPaint) -> bool) -> bool {
        self.paints.iter().all(|(_, paint)| test(paint))
    }
}

// A glyph of a text placed in whole device pixels from the text's top left
// corner.
pub(crate) struct PlacedGlyph<'a> {
    pub(crate) typeface: &'a Typeface,
    pub(crate) key: GlyphMaskKey,
    // The glyph's origin in whole device pixels from the text's top left
    // corner.
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) paint: &'a SpanPaint,
}

#[inline]
fn resolve_span<'a>(
    paints: &'a SpanPaints,
    span: &mut Option<(&'a Range<usize>, &'a SpanPaint, GlyphMaskKey)>,
    typeface: &Typeface,
    (size, scale): (f32, f32),
    offset: usize,
) -> (&'a SpanPaint, GlyphMaskKey) {
    match *span {
        Some((range, paint, key)) if range.contains(&offset) => (paint, key),
        _ => {
            let (range, paint) = paints.span_at(offset);
            let key = paint.mask_key(typeface, size, scale);
            *span = Some((range, paint, key));
            (paint, key)
        }
    }
}

// Calls `visit` with each glyph `layout` draws, placed in whole device pixels
// from the text's top left corner at `scale` device pixels a layout pixel, in
// the paint `paints` give it.
pub(crate) fn visit_placed_glyphs<'a>(
    layout: &'a TextLayout,
    paints: &'a SpanPaints,
    scale: f32,
    mut visit: impl FnMut(PlacedGlyph<'a>),
) {
    #[cfg(not(target_arch = "wasm32"))]
    let single_paint = paints.single();
    for line in 0..layout.line_count() {
        for run in layout.glyph_runs(line) {
            let size = run.size * scale;
            #[cfg(not(target_arch = "wasm32"))]
            {
                let fixed_y = (!run.has_offsets())
                    .then(|| whole::to_i32(whole::round(run.baseline() * scale)));
                let fixed =
                    single_paint.map(|paint| (paint, paint.mask_key(run.typeface, size, scale)));
                let mut span: Option<(&Range<usize>, &SpanPaint, GlyphMaskKey)> = None;
                run.for_each_position(|glyph| {
                    let (paint, key) = match fixed {
                        Some(fixed) => fixed,
                        None => resolve_span(
                            paints,
                            &mut span,
                            run.typeface,
                            (size, scale),
                            glyph.offset,
                        ),
                    };
                    visit(PlacedGlyph {
                        typeface: run.typeface,
                        key: key.with_glyph(glyph.id),
                        x: whole::to_i32(whole::round(glyph.x * scale)),
                        y: fixed_y.unwrap_or_else(|| whole::to_i32(whole::round(glyph.y * scale))),
                        paint,
                    });
                });
            }
            #[cfg(target_arch = "wasm32")]
            {
                let mut span: Option<(&Range<usize>, &SpanPaint, GlyphMaskKey)> = None;
                for glyph in run.positions() {
                    let (paint, key) =
                        resolve_span(paints, &mut span, run.typeface, (size, scale), glyph.offset);
                    visit(PlacedGlyph {
                        typeface: run.typeface,
                        key: key.with_glyph(glyph.id),
                        x: whole::to_i32(whole::round(glyph.x * scale)),
                        y: whole::to_i32(whole::round(glyph.y * scale)),
                        paint,
                    });
                }
            }
        }
    }
}
