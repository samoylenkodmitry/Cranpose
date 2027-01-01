//! A laid-out text's glyphs rasterized into pixels: an image of the text's
//! own, or a renderer's pixels painted over directly.

use cranpose_text::{FontHinting, GlyphId, TextLayout, Typeface};
use cranpose_ui::{
    Color,
    text::{Shadow, TextMotion, TextStyle},
};
use cranpose_ui_graphics::{Point, Rect, float::is_finite_positive, whole};

use crate::{
    glyph_mask::{GlyphMaskCache, GlyphMaskKey},
    layer_paint::LayerPaint,
    text_canvas::{CanvasPaint, PlacedMask, SolidInk, TextCanvas, TextPixelWindow, TextPixels},
    text_glyphs::{DrawGlyphs, SpanPaint, SpanPaints, StyledTextRef, place_glyphs},
    text_shadow::shadow_blur_sigma,
};

// Masks a raster keeps when the renderer's cache is in use elsewhere.
const SCRATCH_MASKS: usize = 64;

/// Whether a raster paints a text's glyphs, or only the shadows under them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlyphInk {
    /// The glyphs, and the shadows of spans that cast one.
    #[default]
    Painted,
    /// Only the shadows, as the shadow a style casts under its text draws.
    Hidden,
}

/// What to rasterize: `layout`, the lines of `text`, its top left corner at
/// `origin` and its pixels cut to `rect`, both in device pixels, `scale` of
/// them a layout pixel. Glyphs whose style names no color paint in
/// `fallback_color`. Every resolved color of the glyphs and their shadows
/// then takes `layer_paint`.
#[derive(Clone, Copy)]
pub struct TextRasterRequest<'a> {
    /// The lines and glyphs.
    pub layout: &'a TextLayout,
    /// The text and its span styles.
    pub text: StyledTextRef<'a>,
    /// The part of the text the pixels cover.
    pub rect: Rect,
    /// Where the text's top left corner sits.
    pub origin: Point,
    /// The style of the whole text, under its span styles.
    pub style: &'a TextStyle,
    /// The color of text whose style names none.
    pub fallback_color: Color,
    /// The paint of the text's layer, over every resolved color.
    pub layer_paint: &'a LayerPaint,
    /// Device pixels per layout pixel.
    pub scale: f32,
    /// Whether the glyphs paint or only their shadows.
    pub ink: GlyphInk,
}

impl<'a> TextRasterRequest<'a> {
    /// `layout` of `text` with its top left corner at the corner of `rect`,
    /// which it covers whole.
    pub fn new(
        layout: &'a TextLayout,
        text: impl Into<StyledTextRef<'a>>,
        rect: Rect,
        style: &'a TextStyle,
        fallback_color: Color,
        scale: f32,
    ) -> Self {
        Self {
            layout,
            text: text.into(),
            rect,
            origin: Point::new(rect.x, rect.y),
            style,
            fallback_color,
            layer_paint: &LayerPaint::NONE,
            scale,
            ink: GlyphInk::Painted,
        }
    }

    /// The request with the text's top left corner at `origin`.
    pub fn with_origin(self, origin: Point) -> Self {
        Self { origin, ..self }
    }

    /// The request with its colors under `layer_paint`.
    pub fn with_layer_paint(self, layer_paint: &'a LayerPaint) -> Self {
        Self {
            layer_paint,
            ..self
        }
    }

    /// The request painting with `ink`.
    pub fn with_ink(self, ink: GlyphInk) -> Self {
        Self { ink, ..self }
    }

    pub(crate) fn is_degenerate(&self) -> bool {
        self.text.is_empty()
            || self.rect.width <= 0.0
            || self.rect.height <= 0.0
            || !is_finite_positive(self.scale)
    }

    // How the glyphs move: kept to whole device pixels when static.
    pub(crate) fn motion(&self) -> TextMotion {
        self.style
            .paragraph_style
            .text_motion
            .unwrap_or(TextMotion::Static)
    }

    // The box a brush is sampled across: the whole layout.
    fn brush_rect(&self) -> Rect {
        Rect {
            x: self.origin.x,
            y: self.origin.y,
            width: self.layout.width() * self.scale,
            height: self.layout.height() * self.scale,
        }
    }
}

/// `request`'s text rasterized into an image of its own covering
/// `request.rect`, straight alpha. `None` for an empty text or rect.
pub fn rasterize_text(
    request: TextRasterRequest<'_>,
    glyph_cache: Option<&mut GlyphMaskCache>,
) -> Option<TextPixels> {
    if request.is_degenerate() {
        return None;
    }
    let mut paints = SpanPaints::default();
    paints.fill(request, hinting_in(&glyph_cache, request));
    let solid = request.ink == GlyphInk::Painted && paints.all(SpanPaint::is_solid);
    let width = whole::to_i32(whole::ceil(request.rect.width)).max(1);
    let height = whole::to_i32(whole::ceil(request.rect.height)).max(1);
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    let mut canvas = if solid {
        TextCanvas::solid(width, height)
    } else {
        TextCanvas::blended(width, height)
    };
    paint_glyphs(request, &paints, glyph_cache, &mut canvas);
    canvas.into_pixels()
}

/// Paints `request`'s glyphs straight over `window`, which covers
/// `request.rect`, as the text's own image would draw there. Returns false,
/// painting nothing, for a text that needs an image of its own: one in
/// motion, or one with a gradient or a shadow.
pub fn paint_text(
    request: TextRasterRequest<'_>,
    glyph_cache: Option<&mut GlyphMaskCache>,
    window: TextPixelWindow<'_>,
) -> bool {
    if request.is_degenerate() {
        return true;
    }
    let mut paints = SpanPaints::default();
    paints.fill(request, hinting_in(&glyph_cache, request));
    if request.motion() != TextMotion::Static
        || request.ink == GlyphInk::Hidden
        || !paints.all(SpanPaint::is_solid)
    {
        return false;
    }
    paint_glyphs(request, &paints, glyph_cache, &mut TextCanvas::over(window));
    true
}

// How `glyph_cache` hints the glyphs of `request`; a cache of the call's own
// hints none.
fn hinting_in(
    glyph_cache: &Option<&mut GlyphMaskCache>,
    request: TextRasterRequest<'_>,
) -> FontHinting {
    glyph_cache
        .as_ref()
        .map_or(FontHinting::None, |cache| cache.hinting(request.motion()))
}

// Paints each glyph of `request` over `canvas`, which covers
// `request.rect`, its mask from `glyph_cache` or from a cache of the call's
// own when that is in use.
fn paint_glyphs(
    request: TextRasterRequest<'_>,
    paints: &SpanPaints,
    glyph_cache: Option<&mut GlyphMaskCache>,
    canvas: &mut TextCanvas<'_>,
) {
    let mut scratch = None;
    let masks = match glyph_cache {
        Some(cache) => cache,
        None => scratch.insert(scratch_masks()),
    };
    let (origin, rect) = (request.origin, request.rect);
    let offset = if origin.x.to_bits() == rect.x.to_bits() && origin.y.to_bits() == rect.y.to_bits()
    {
        (0, 0)
    } else {
        origin_offset(origin, Point::new(rect.x, rect.y), request.motion())
    };
    let painter = GlyphPainter {
        request: &request,
        brush_rect: request.brush_rect(),
        offset,
        masks,
        canvas,
    };
    place_glyphs(request.layout, paints, request.scale, painter);
}

// Paints the glyphs of a text over a canvas.
struct GlyphPainter<'p, 'c, 'a> {
    request: &'p TextRasterRequest<'a>,
    brush_rect: Rect,
    // From the text's top left corner to the canvas's, in whole pixels.
    offset: (i32, i32),
    masks: &'p mut GlyphMaskCache,
    canvas: &'p mut TextCanvas<'c>,
}

// What a painter's glyphs of one span share in one typeface and size.
struct PainterStyle<'a> {
    key: GlyphMaskKey,
    paint: CanvasPaint<'a>,
    // How far past a glyph's mask its shadow reaches, in pixels.
    margin: i32,
    #[cfg(feature = "color-glyphs")]
    text_color: Color,
}

impl<'a> DrawGlyphs<'a> for GlyphPainter<'_, '_, '_> {
    type Paint = SpanPaint;
    type Style = PainterStyle<'a>;

    #[inline]
    fn style(
        &mut self,
        span: &'a SpanPaint,
        typeface: &'a Typeface,
        size: f32,
        scale: f32,
    ) -> PainterStyle<'a> {
        let request = self.request;
        let ink = match request.ink {
            GlyphInk::Painted => 1.0,
            GlyphInk::Hidden => 0.0,
        };
        let alpha = span.alpha * ink;
        PainterStyle {
            key: span.drawing.mask_key(typeface, size, scale),
            paint: CanvasPaint {
                brush: &span.brush,
                alpha,
                solid: SolidInk::of(&span.brush, alpha),
                shadow: span.shadow,
                brush_rect: self.brush_rect,
                canvas_origin: Point::new(request.rect.x, request.rect.y),
                scale,
                static_motion: request.motion() == TextMotion::Static,
            },
            margin: span.shadow.map_or(0, |shadow| shadow_margin(shadow, scale)),
            #[cfg(feature = "color-glyphs")]
            text_color: span.text_color,
        }
    }

    #[inline]
    fn draw(
        &mut self,
        style: &PainterStyle<'a>,
        typeface: &'a Typeface,
        glyph: GlyphId,
        at: (i32, i32),
    ) {
        let (x, y) = (at.0 + self.offset.0, at.1 + self.offset.1);
        let area = (self.canvas.width, self.canvas.height);
        let key = style.key.with_glyph(glyph);
        #[cfg(feature = "color-glyphs")]
        if typeface.is_color()
            && let Some(colored) = self.masks.colored(key, typeface, style.text_color)
        {
            let placed = PlacedMask::at(&colored.mask, x, y);
            if overlaps(placed, area, style.margin) {
                let opacity = match self.request.ink {
                    GlyphInk::Painted => style.text_color.3,
                    GlyphInk::Hidden => 0.0,
                };
                let layer = (opacity, self.request.layer_paint);
                self.canvas
                    .paint_colors((placed, &colored.colors), &style.paint, layer);
            }
            return;
        }
        let Some(mask) = self.masks.mask_of(key, typeface) else {
            return;
        };
        let placed = PlacedMask::at(mask, x, y);
        if overlaps(placed, area, style.margin) {
            self.canvas.paint(placed, &style.paint);
        }
    }
}

// How far `shadow` reaches past the glyph that casts it, in pixels.
#[cold]
#[inline(never)]
fn shadow_margin(shadow: Shadow, scale: f32) -> i32 {
    let reach = shadow.offset.x.abs().max(shadow.offset.y.abs()) * scale;
    let blur = shadow_blur_sigma((shadow.blur_radius * scale).max(0.0)) * 3.0;
    whole::to_i32(whole::ceil(reach + blur)) + 1
}

// One out-of-line copy of software rounding for the cold clipped-origin path,
// keeping `whole::round`'s `#[inline(always)]` body from multiplying on Xtensa.
#[cold]
#[inline(never)]
fn round_offset_i32(value: f32) -> i32 {
    whole::to_i32(whole::round(value))
}

// Whole-pixel canvas offset from the text origin to the clip origin.
#[cold]
#[inline(never)]
fn origin_offset(origin: Point, clip: Point, motion: TextMotion) -> (i32, i32) {
    let axis = |from: f32, to: f32| match motion {
        TextMotion::Static => round_offset_i32(from).saturating_sub(round_offset_i32(to)),
        TextMotion::Animated => round_offset_i32(from - to),
    };
    (axis(origin.x, clip.x), axis(origin.y, clip.y))
}

// The cache of a raster made while the renderer's is in use elsewhere. Out
// of line, as a raster mostly has the renderer's.
#[inline(never)]
fn scratch_masks() -> GlyphMaskCache {
    GlyphMaskCache::with_capacity_at_least_one(SCRATCH_MASKS)
}

// Whether `placed`, grown by `margin` pixels, overlaps a canvas `area`.
fn overlaps(placed: PlacedMask<'_>, (width, height): (u32, u32), margin: i32) -> bool {
    let size = |value: usize| i32::try_from(value).unwrap_or(i32::MAX);
    let extent = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    placed.x - margin < extent(width)
        && placed.y - margin < extent(height)
        && placed.x + size(placed.mask.width) + margin > 0
        && placed.y + size(placed.mask.height) + margin > 0
}
