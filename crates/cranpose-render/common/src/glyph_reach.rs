//! Where a laid-out text's glyphs draw: across the visible text of its
//! lines, and wherever the ink of a glyph reaches past them.

use cranpose_text::{SynthesizedStyle, TextLayout};
use cranpose_ui::text::{RangeStyle, Shadow, SpanStyle, TextDrawStyle, TextStyle};
use cranpose_ui_graphics::{Rect, float::is_finite_positive, whole};

use crate::{
    geometry::blur_reach_for_minimum_scale,
    glyph_mask::STROKE_MITER_LIMIT,
    text_glyphs::{FAKE_BOLD_MAX_RATIO, FAKE_ITALIC_SKEW},
};

/// How far past their outlines a text's glyphs put ink, and its shadows
/// past that, in layout pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InkSpread {
    // Around every outline: a stroke's outer half or a synthesized bold's,
    // as far as a miter at the limit reaches, and past that the farthest
    // shadow's offset and blur.
    around: f32,
    // How far right a pixel of height above the baseline moves the ink.
    skew: f32,
}

impl InkSpread {
    /// How far past their outlines glyphs put ink when stroked `stroke`
    /// layout pixels wide, zero for a fill, and drawn with the bold and the
    /// italic `synthesized` names: a stroke's outer half, or a synthesized
    /// bold's, and the slant of an italic.
    pub fn of(stroke: f32, synthesized: SynthesizedStyle) -> Self {
        // A glyph is stroked or emboldened, never both.
        let embolden = synthesized
            .bold_size
            .map_or(0.0, |size| size * FAKE_BOLD_MAX_RATIO);
        Self {
            around: stroke.max(embolden) * 0.5 * STROKE_MITER_LIMIT,
            skew: if synthesized.italic {
                FAKE_ITALIC_SKEW
            } else {
                0.0
            },
        }
    }

    /// How far past their outlines the glyphs of a text in `style` with
    /// `spans`, laid out as `layout`, put ink, and its shadows past that.
    pub fn of_text(
        style: &TextStyle,
        spans: &[RangeStyle<SpanStyle>],
        layout: &TextLayout,
    ) -> Self {
        let styles =
            || std::iter::once(&style.span_style).chain(spans.iter().map(|span| &span.item));
        let stroke = styles().map(stroke_width).fold(0.0, f32::max);
        let shadow = styles()
            .filter_map(|span| span.shadow)
            .map(shadow_reach)
            .fold(0.0, f32::max);
        let glyphs = Self::of(stroke, layout.synthesized_style());
        Self {
            around: glyphs.around + shadow,
            ..glyphs
        }
    }

    #[inline]
    fn is_zero(self) -> bool {
        self.around == 0.0 && self.skew == 0.0
    }

    // `outlines`, a box around glyph outlines in units of `rect` at `scale`
    // a layout pixel, grown by how far the glyphs put ink past them: the
    // spread on every side, and across, the slant over the box's height.
    fn grow(self, outlines: Rect, scale: f32) -> Rect {
        let around = self.around * scale;
        let across = around + self.skew * outlines.height;
        Rect {
            x: outlines.x - across,
            y: outlines.y - around,
            width: outlines.width + 2.0 * across,
            height: outlines.height + 2.0 * around,
        }
    }
}

// How far `shadow` reaches past the ink it copies, on every side: its
// offset and its blur, at any scale of one device pixel a layout pixel or
// more.
fn shadow_reach(shadow: Shadow) -> f32 {
    let blur = if shadow.blur_radius > 0.0 {
        blur_reach_for_minimum_scale(shadow.blur_radius, 1.0)
    } else {
        0.0
    };
    shadow.offset.x.abs().max(shadow.offset.y.abs()) + blur
}

// How wide a stroke `style` draws its glyphs with, in layout pixels; zero
// for filled glyphs.
fn stroke_width(style: &SpanStyle) -> f32 {
    match style.draw_style {
        Some(TextDrawStyle::Stroke { width }) if is_finite_positive(width) => width,
        _ => 0.0,
    }
}

/// The part of `rect` in which the glyphs of `layout` draw, `layout` drawn
/// from `rect`'s top left corner at `scale` units of `rect` a layout pixel:
/// across the visible text of its lines, and past them or past `rect`
/// wherever the ink of a glyph, spread by `spread`, or its shadows reach.
/// Its left and right edges lie on whole units from that corner, so that
/// the part rasterizes on the grid the whole text does. A renderer draws a
/// text's glyphs and their shadows in this part.
#[inline]
pub fn glyph_part(rect: Rect, layout: &TextLayout, scale: f32, spread: InkSpread) -> Rect {
    let (left, top, right, bottom) = scaled_part_from_corner((rect, layout, scale), spread);
    Rect {
        x: rect.x + left,
        y: rect.y + top,
        width: right - left,
        height: bottom - top,
    }
}

/// The `[x0, y0, x1, y1]` logical edges of [`glyph_part`], in the same units as
/// `rect`. When `extra` is `None` or has unit scale and zero spread, skips the
/// scale multiplies and spread expansion.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub fn glyph_part_edges(
    rect: Rect,
    layout: &TextLayout,
    extra: Option<(f32, InkSpread)>,
) -> [f32; 4] {
    let (left, top, right, bottom) = match extra {
        Some((scale, spread)) if scale.to_bits() != 1.0_f32.to_bits() || !spread.is_zero() => {
            scaled_part_from_corner((rect, layout, scale), spread)
        }
        _ => {
            let ink = layout.glyph_reach();
            let left = whole::floor(ink.x);
            let right = whole::ceil(ink.x + ink.width);
            let bottom = (ink.y + ink.height).max(rect.height);
            (left, ink.y, right, bottom)
        }
    };
    [rect.x + left, rect.y + top, rect.x + right, rect.y + bottom]
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn scaled_part_from_corner(
    (rect, layout, scale): (Rect, &TextLayout, f32),
    spread: InkSpread,
) -> (f32, f32, f32, f32) {
    let reach = reach_from_corner((rect, layout, scale), spread);
    let left = whole::floor(reach.x);
    (
        left,
        reach.y,
        whole::ceil(reach.x + reach.width),
        reach.y + reach.height,
    )
}

// The box around `rect` and the ink the glyphs of `layout`, drawn from its
// top left corner and spread by `spread`, put past it, in layout pixels:
// `glyph_part` at a scale of one, unrounded. A reader that tests pixels
// against it allows for the antialiased edge, as the containment slack and
// the rounded clip's margin do.
pub(crate) fn glyph_bounds(rect: Rect, layout: &TextLayout, spread: InkSpread) -> Rect {
    let reach = reach_from_corner((rect, layout, 1.0), spread);
    rect.union(Rect {
        x: rect.x + reach.x,
        y: rect.y + reach.y,
        ..reach
    })
}

// Where the glyphs of `layout`, drawn from the top left corner of `rect` at
// `scale` units of `rect` a layout pixel and spread by `spread`, put ink,
// in units of `rect` from that corner, unrounded: down at least to the
// bottom of `rect`. A slant moves each point of a glyph by its height from
// the glyph's baseline, which lies within that height.
#[inline]
fn reach_from_corner((rect, layout, scale): (Rect, &TextLayout, f32), spread: InkSpread) -> Rect {
    let ink = layout.glyph_reach();
    let top = ink.y * scale;
    let bottom = ((ink.y + ink.height) * scale).max(rect.height);
    spread.grow(
        Rect {
            x: ink.x * scale,
            y: top,
            width: ink.width * scale,
            height: bottom - top,
        },
        scale,
    )
}

// Where the glyphs of `layout`, drawn from the top left corner of `rect`
// and spread by `spread`, put ink, in layout pixels: the box around their
// outlines, grown by the spread; `None` when the layout has no such box.
pub(crate) fn outline_bounds(rect: Rect, layout: &TextLayout, spread: InkSpread) -> Option<Rect> {
    let outlines = layout.outline_box()?;
    Some(spread.grow(outlines.translate(rect.x, rect.y), 1.0))
}
