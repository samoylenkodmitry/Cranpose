//! The glyphs of a laid-out text placed on a renderer's pixels, each with
//! the paint of the span it draws.

use std::ops::Range;

use cranpose_text::{
    FontHinting, FontSynthesis, GlyphId, GlyphRun, PositionedGlyph, TextLayout, Typeface,
};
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

    #[inline]
    pub(crate) fn is_plain(&self) -> bool {
        self.span_styles.is_empty()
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

// How the glyphs of a span are drawn into their masks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphDrawing {
    // The stroke width of stroked text, in layout pixels.
    pub(crate) stroke: Option<f32>,
    weight: FontWeight,
    style: FontStyle,
    synthesis: FontSynthesis,
    hinting: FontHinting,
}

impl GlyphDrawing {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn of(style: &SpanStyle, hinting: FontHinting) -> Self {
        Self {
            stroke: match style.draw_style {
                Some(TextDrawStyle::Stroke { width }) if width.is_finite() && width > 0.0 => {
                    Some(width)
                }
                _ => None,
            },
            weight: style.font_weight.unwrap_or_default(),
            style: style.font_style.unwrap_or_default(),
            synthesis: style.font_synthesis.unwrap_or(FontSynthesis::All),
            hinting,
        }
    }

    // The key of the masks that glyphs of `typeface` are drawn into this way,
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

// The shadow that `style` draws, `None` for one that shows nothing.
pub(crate) fn drawn_shadow(style: &SpanStyle) -> Option<Shadow> {
    style.shadow.filter(|shadow| shadow.color.3 > 0.0)
}

// What the alpha of the brush of `style` is multiplied by.
pub(crate) fn brush_alpha(style: &SpanStyle) -> f32 {
    style.alpha.unwrap_or(1.0).clamp(0.0, 1.0)
}

/// What a span of a text paints its glyphs with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpanPaint {
    pub(crate) brush: Brush,
    // What the brush's alpha is multiplied by.
    pub(crate) alpha: f32,
    pub(crate) shadow: Option<Shadow>,
    pub(crate) drawing: GlyphDrawing,
    // The color of the text before its layer's paint, black under a gradient:
    // a color glyph draws in its opacity, and the parts of it that a font
    // leaves to the text in the color.
    #[cfg(feature = "color-glyphs")]
    pub(crate) text_color: Color,
}

impl SpanPaint {
    // The paint of a span in `style`, glyphs whose style names no color in
    // `fallback`.
    pub(crate) fn of(style: &SpanStyle, fallback: Color, hinting: FontHinting) -> Self {
        let (brush, alpha) = match &style.brush {
            Some(brush) => (brush.clone(), brush_alpha(style)),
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
            shadow: drawn_shadow(style),
            drawing: GlyphDrawing::of(style, hinting),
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

    // Whether the paint is one color, with no shadow.
    pub(crate) fn is_solid(&self) -> bool {
        matches!(self.brush, Brush::Solid(_)) && self.shadow.is_none()
    }
}

// The paint of a span that draws in one color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SolidPaint {
    pub(crate) color: Color,
    pub(crate) drawing: GlyphDrawing,
}

impl SolidPaint {
    // The paint of a span in `style` of `request`'s text: the color of its
    // `SpanPaint`. `None` for a gradient, a shadow or a stroke.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn of(
        style: &SpanStyle,
        request: &TextRasterRequest<'_>,
        hinting: FontHinting,
    ) -> Option<Self> {
        let (color, alpha) = match &style.brush {
            Some(Brush::Solid(color)) => (*color, brush_alpha(style)),
            Some(_) => return None,
            None => (style.resolve_foreground_color(request.fallback_color), 1.0),
        };
        let shows = |shadow: Shadow| request.layer_paint.color(shadow.color).3 > 0.0;
        let drawing = GlyphDrawing::of(style, hinting);
        if drawing.stroke.is_some() || drawn_shadow(style).is_some_and(shows) {
            return None;
        }
        let color = request.layer_paint.color(color);
        Some(Self {
            color: Color(color.0, color.1, color.2, color.3 * alpha),
            drawing,
        })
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
pub(crate) struct SpanPaints<P = SpanPaint> {
    paints: SmallVec<[(Range<usize>, P); 2]>,
}

impl<P> Default for SpanPaints<P> {
    fn default() -> Self {
        Self {
            paints: SmallVec::new(),
        }
    }
}

impl SpanPaints {
    // Holds the paints of `request`'s text in its style, a span's style over
    // the text's, under the request's layer paint, their glyphs hinted as
    // `hinting` says. The caller's list fills in place: one built here would
    // move out whole, as the visit borrows it.
    pub(crate) fn fill(&mut self, request: TextRasterRequest<'_>, hinting: FontHinting) {
        self.paints.clear();
        visit_span_styles(request.text, request.style, |range, merged| {
            let paint = SpanPaint::of(merged, request.fallback_color, hinting);
            self.push(range, paint.painted(request.layer_paint));
        });
    }

    // Whether every span paints with `test` true.
    pub(crate) fn all(&self, test: impl Fn(&SpanPaint) -> bool) -> bool {
        self.paints.iter().all(|(_, paint)| test(paint))
    }
}

impl<P: PartialEq> SpanPaints<P> {
    // Adds the span after the last one, or lengthens that one when it paints
    // alike.
    pub(crate) fn push(&mut self, range: Range<usize>, paint: P) {
        match self.paints.last_mut() {
            Some((last, last_paint)) if *last_paint == paint => last.end = range.end,
            _ => self.paints.push((range, paint)),
        }
    }

    // The span of the character at `offset` and its paint.
    pub(crate) fn span_at(&self, offset: usize) -> (&Range<usize>, &P) {
        let at = self
            .paints
            .partition_point(|(range, _)| range.end <= offset)
            .min(self.paints.len() - 1);
        let (range, paint) = &self.paints[at];
        (range, paint)
    }

    // The sole span's paint when the whole text shares one style.
    pub(crate) fn single(&self) -> Option<&P> {
        match self.paints.as_slice() {
            [(_, paint)] => Some(paint),
            _ => None,
        }
    }
}

// What draws a text's glyphs as `place_glyphs` places them, each in whole
// device pixels from the text's top left corner.
pub(crate) trait DrawGlyphs<'a> {
    type Paint: PartialEq + 'a;
    // What the glyphs of one span share in one typeface and size.
    type Style;

    // The style of the glyphs of `typeface` that `paint` paints, at `size`
    // device pixels per em and `scale` device pixels a layout pixel.
    fn style(
        &mut self,
        paint: &'a Self::Paint,
        typeface: &'a Typeface,
        size: f32,
        scale: f32,
    ) -> Self::Style;

    fn draw(&mut self, style: &Self::Style, typeface: &'a Typeface, glyph: GlyphId, at: (i32, i32));
}

// forwards on purpose: erases the visitor type so cold multi-span placement
// shares one `for_each_position` body instead of duplicating it per consumer.
#[cold]
#[inline(never)]
fn visit_run_positions(run: &GlyphRun<'_>, visit: &mut dyn FnMut(PositionedGlyph)) {
    run.for_each_position(visit);
}

// Gives `to` each glyph `layout` draws at `scale` device pixels a layout
// pixel, all in `paint`.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn place_single_paint_glyphs<'a, D: DrawGlyphs<'a>>(
    layout: &'a TextLayout,
    paint: &'a D::Paint,
    scale: f32,
    mut to: D,
) {
    for line in 0..layout.line_count() {
        for run in layout.glyph_runs(line) {
            let typeface = run.typeface;
            let size = run.size * scale;
            let fixed_y =
                (!run.has_offsets()).then(|| whole::to_i32(whole::round(run.baseline() * scale)));
            let style = to.style(paint, typeface, size, scale);
            run.for_each_position(|glyph| {
                let x = whole::to_i32(whole::round(glyph.x * scale));
                let y = fixed_y.unwrap_or_else(|| whole::to_i32(whole::round(glyph.y * scale)));
                to.draw(&style, typeface, glyph.id, (x, y));
            });
        }
    }
}

// Gives `to` each glyph `layout` draws at `scale` device pixels a layout
// pixel, for a text with multiple span paints.
#[cold]
#[inline(never)]
pub(crate) fn place_multi_paint_glyphs<'a, D: DrawGlyphs<'a>>(
    layout: &'a TextLayout,
    paints: &'a SpanPaints<D::Paint>,
    scale: f32,
    mut to: D,
) {
    for line in 0..layout.line_count() {
        for run in layout.glyph_runs(line) {
            let typeface = run.typeface;
            let size = run.size * scale;
            let fixed_y =
                (!run.has_offsets()).then(|| whole::to_i32(whole::round(run.baseline() * scale)));
            // The span of the glyph before.
            let mut span: Option<(&Range<usize>, D::Style)> = None;
            visit_run_positions(&run, &mut |glyph| {
                span.take_if(|(range, _)| !range.contains(&glyph.offset));
                let (_, style) = span.get_or_insert_with(|| {
                    let (range, paint) = paints.span_at(glyph.offset);
                    (range, to.style(paint, typeface, size, scale))
                });
                let x = whole::to_i32(whole::round(glyph.x * scale));
                let y = fixed_y.unwrap_or_else(|| whole::to_i32(whole::round(glyph.y * scale)));
                to.draw(style, typeface, glyph.id, (x, y));
            });
        }
    }
}

// Gives `to` each glyph `layout` draws at `scale` device pixels a layout
// pixel, in the paint `paints` give it.
#[inline]
pub(crate) fn place_glyphs<'a, D: DrawGlyphs<'a>>(
    layout: &'a TextLayout,
    paints: &'a SpanPaints<D::Paint>,
    scale: f32,
    mut to: D,
) {
    let single_paint = paints.single();
    for line in 0..layout.line_count() {
        for run in layout.glyph_runs(line) {
            let typeface = run.typeface;
            let size = run.size * scale;
            let fixed_y =
                (!run.has_offsets()).then(|| whole::to_i32(whole::round(run.baseline() * scale)));
            let fixed = single_paint.map(|paint| to.style(paint, typeface, size, scale));
            // The span of the glyph before.
            let mut span: Option<(&Range<usize>, D::Style)> = None;
            run.for_each_position(|glyph| {
                let style = match &fixed {
                    Some(style) => style,
                    None => {
                        span.take_if(|(range, _)| !range.contains(&glyph.offset));
                        let (_, style) = span.get_or_insert_with(|| {
                            let (range, paint) = paints.span_at(glyph.offset);
                            (range, to.style(paint, typeface, size, scale))
                        });
                        style
                    }
                };
                let x = whole::to_i32(whole::round(glyph.x * scale));
                let y = fixed_y.unwrap_or_else(|| whole::to_i32(whole::round(glyph.y * scale)));
                to.draw(style, typeface, glyph.id, (x, y));
            });
        }
    }
}
