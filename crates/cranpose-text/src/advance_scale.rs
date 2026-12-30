use cranpose_ui_graphics::whole;
use harfrust::{Scale, font::Font};
use read_fonts::types::GlyphId as FontGlyphId;

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
use crate::layout_input::AdvanceRounding;
use crate::{
    glyph_id::GlyphId, layout_input::LayoutInput, shaped_glyphs::ShapedGlyph, shaper::MovedBy,
    text_layout::font_units, typeface::Typeface,
};

// How far under a whole number of device pixels a size still counts as it:
// more than the product of a size and a density is off by.
const SIZE_ERROR: f32 = 1.0 / 256.0;

// The size the glyphs of a run draw at and its pixels per design unit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AdvanceScale {
    pub(crate) size: f32,
    pub(crate) scale: f32,
    // The pixels per design unit at the size the text asks for.
    #[cfg(feature = "whole-advances")]
    asked: f32,
}

impl AdvanceScale {
    // The scale of the text of span `span` of `input` in `face`.
    #[inline]
    pub(crate) fn of(input: &LayoutInput<'_>, span: usize, face: &Typeface) -> Self {
        let asked = input.spans[span].size;
        let grid = input.lengths.grid;
        let size = if measured_size(input, asked).is_some() && face.takes_whole_sizes() {
            whole::round(asked * grid) / grid
        } else {
            asked
        };
        let units = f32::from(face.units_per_em());
        Self {
            size,
            scale: size / units,
            #[cfg(feature = "whole-advances")]
            asked: asked / units,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn of_parts(
        asked: f32,
        grid: f32,
        advances: AdvanceRounding,
        face: &Typeface,
    ) -> Self {
        let size =
            if measured_size_parts(advances, grid, asked).is_some() && face.takes_whole_sizes() {
                whole::round(asked * grid) / grid
            } else {
                asked
            };
        let units = f32::from(face.units_per_em());
        Self {
            size,
            scale: size / units,
            #[cfg(feature = "whole-advances")]
            asked: asked / units,
        }
    }

    // The scale a line takes the extent of the text's font at: the one of the
    // size the text asks for, whatever size its glyphs draw at.
    #[inline]
    pub(crate) fn of_line(self) -> f32 {
        #[cfg(feature = "whole-advances")]
        let scale = self.asked;
        #[cfg(not(feature = "whole-advances"))]
        let scale = self.scale;
        scale
    }

    // `advance` design units in pixels.
    #[inline]
    pub(crate) fn pixels(self, advance: i32) -> f32 {
        font_units(advance) * self.scale
    }
}

// The whole device pixels Android measures text of `size` in `input` at: it
// drops the part of one more. `None` where advances do not round, and for
// text smaller than a device pixel.
#[inline]
fn measured_size(input: &LayoutInput<'_>, size: f32) -> Option<f32> {
    if !input.lengths.advances.rounds_glyphs() {
        return None;
    }
    let measured = whole::floor(size * input.lengths.grid + SIZE_ERROR);
    (measured >= 1.0).then_some(measured)
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
#[inline]
fn measured_size_parts(advances: AdvanceRounding, grid: f32, size: f32) -> Option<f32> {
    if !advances.rounds_glyphs() {
        return None;
    }
    let measured = whole::floor(size * grid + SIZE_ERROR);
    (measured >= 1.0).then_some(measured)
}

// The letter spacing of a span of `input` of `size` that asks for `spacing`.
// Android keeps it in ems, so it counts at the size the text measures at.
#[inline]
pub(crate) fn letter_spacing(input: &LayoutInput<'_>, size: f32, spacing: f32) -> f32 {
    let Some(measured) = measured_size(input, size) else {
        return spacing;
    };
    let pixels = spacing * measured / size;
    let pixels = if input.lengths.advances.rounds_spacing() {
        whole::round(pixels)
    } else {
        pixels
    };
    pixels / input.lengths.grid
}

// Bits of the fraction of a device pixel for a design unit, of a sum of
// device pixels, and of the design units for a device pixel.
const PER_UNIT: u32 = 24;
const PIXELS: u32 = 10;
const PER_PIXEL: u32 = 12;

// FreeType rounds an advance to a 64th of a pixel before a whole one, which
// takes one just short of a half up.
const HALF_UP: i64 = (1 << (PER_UNIT - 1)) + (1 << (PER_UNIT - 7));

// Gives `glyphs` of a span of `input` of `size`, which draw at `scale` and
// whose advances of `font` were `moved`, the advances Android measures, in
// the design units that end nearest to them: a run draws from its glyphs and
// its size alone. Each takes up what the units of the ones before it left.
// Android shapes each word on its own, so nothing kerns with `space`.
pub(crate) fn round_advances(
    (input, size): (&LayoutInput<'_>, f32),
    (font, moved): (&Font, MovedBy),
    scale: AdvanceScale,
    space: Option<GlyphId>,
    glyphs: &mut [ShapedGlyph],
) {
    let Some(measured) = measured_size(input, size) else {
        return;
    };
    let whole_kerning = input.lengths.advances.rounds_spacing();
    let per_unit =
        (i64::from(whole::to_i32(measured)) << PER_UNIT) / i64::from(font.units_per_em());
    let per_pixel = f32::from(1_u16 << PER_PIXEL) / (scale.scale * input.lengths.grid);
    let per_pixel = i64::from(whole::to_i32(whole::round(per_pixel)));
    let metrics = font.glyph_metrics();
    let metrics = metrics.scaled(Scale::default());
    let half = |bits: u32| 1_i64 << (bits - 1);
    let mut units = half(PIXELS + PER_PIXEL);
    let mut rest = glyphs.iter_mut().peekable();
    while let Some(glyph) = rest.next() {
        // A mark has no advance, whatever its font gives it.
        if glyph.advance != 0 {
            let id = glyph.id();
            let next = rest.peek();
            let kerned = next.is_some_and(|next| next.unsafe_to_break());
            let own = if kerned || moved == MovedBy::Shaping {
                metrics.h_advance(FontGlyphId::new(id.0))
            } else {
                glyph.advance
            };
            let mut pixels = ((i64::from(own) * per_unit + HALF_UP) >> PER_UNIT) << PIXELS;
            let kern = i64::from(glyph.advance) - i64::from(own);
            let by_space = |space| id == space || next.is_some_and(|next| next.id() == space);
            if kern != 0 && !space.is_some_and(by_space) {
                pixels += (kern * per_unit) >> (PER_UNIT - PIXELS);
                if whole_kerning {
                    pixels = ((pixels + half(PIXELS)) >> PIXELS) << PIXELS;
                }
            }
            units += pixels * per_pixel;
        }
        let advance = units >> (PIXELS + PER_PIXEL);
        units -= advance << (PIXELS + PER_PIXEL);
        glyph.advance = i32::try_from(advance).unwrap_or(i32::MAX);
    }
}

// Precomputed fixed-point rounding parameters for the short ASCII fast path,
// matching `round_advances` bit-for-bit on `whole-advances` builds.
#[cfg(all(
    feature = "whole-advances",
    not(any(target_arch = "wasm32", target_os = "espidf"))
))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShortRounding {
    per_unit: i64,
    per_pixel: i64,
    whole_kerning: bool,
    space: Option<GlyphId>,
}

#[cfg(all(
    feature = "whole-advances",
    not(any(target_arch = "wasm32", target_os = "espidf"))
))]
impl ShortRounding {
    pub(crate) fn of(
        (size, grid, advances): (f32, f32, AdvanceRounding),
        (font, typeface): (&Font, &Typeface),
        scale: AdvanceScale,
    ) -> Option<Self> {
        let measured = measured_size_parts(advances, grid, size)?;
        let per_unit =
            (i64::from(whole::to_i32(measured)) << PER_UNIT) / i64::from(typeface.units_per_em());
        let per_pixel = f32::from(1_u16 << PER_PIXEL) / (scale.scale * grid);
        let per_pixel = i64::from(whole::to_i32(whole::round(per_pixel)));
        Some(Self {
            per_unit,
            per_pixel,
            whole_kerning: advances.rounds_spacing(),
            space: typeface.space(),
        })
    }

    pub(crate) fn round_inline(
        self,
        len: usize,
        glyph_ids: &[u16],
        own: &[i32],
        kerns: &[i32],
        out: &mut [i32],
    ) {
        let half = |bits: u32| 1_i64 << (bits - 1);
        let mut units = half(PIXELS + PER_PIXEL);
        for index in 0..len {
            let own_advance = own[index];
            let kern = kerns[index];
            if own_advance + kern != 0 {
                let id = GlyphId(u32::from(glyph_ids[index]));
                let next_id = glyph_ids.get(index + 1).map(|&gid| GlyphId(u32::from(gid)));
                let mut pixels =
                    ((i64::from(own_advance) * self.per_unit + HALF_UP) >> PER_UNIT) << PIXELS;
                let by_space = |space| id == space || next_id == Some(space);
                if kern != 0 && !self.space.is_some_and(by_space) {
                    pixels += (i64::from(kern) * self.per_unit) >> (PER_UNIT - PIXELS);
                    if self.whole_kerning {
                        pixels = ((pixels + half(PIXELS)) >> PIXELS) << PIXELS;
                    }
                }
                units += pixels * self.per_pixel;
            }
            let advance = units >> (PIXELS + PER_PIXEL);
            units -= advance << (PIXELS + PER_PIXEL);
            out[index] = i32::try_from(advance).unwrap_or(i32::MAX);
        }
    }
}
