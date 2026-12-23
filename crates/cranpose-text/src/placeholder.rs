use cranpose_ui_graphics::whole;

use crate::{glyph_id::GlyphId, line_box::FontExtent, unit::TextUnit};

/// The room left in a line of text for content that is not text: Compose's
/// `Placeholder`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placeholder {
    /// How much of the line it takes, in `Sp` or as a multiple of the font
    /// size around it.
    pub width: TextUnit,
    /// How tall it is, in `Sp` or as a multiple of the font size around it.
    pub height: TextUnit,
    /// Where it sits in the height of its line.
    pub placeholder_vertical_align: PlaceholderVerticalAlign,
}

/// Where a [`Placeholder`] sits in the height of its line. A line grows
/// where the placeholder does not fit it. Compose's
/// `PlaceholderVerticalAlign`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceholderVerticalAlign {
    /// Its bottom is on the baseline.
    AboveBaseline,
    /// Its top is at the top of the line.
    Top,
    /// Its bottom is at the bottom of the line.
    Bottom,
    /// Its middle is in the middle of the line.
    Center,
    /// Its top is at the top of the text before it.
    TextTop,
    /// Its bottom is at the bottom of the text before it.
    TextBottom,
    /// Its middle is in the middle of the text before it.
    TextCenter,
}

/// A [`Placeholder`] with its sizes in pixels, in a paragraph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaceholderBox {
    /// The span it takes the place of, whose text is U+FFFC, the object
    /// replacement character, and what follows it with no line break
    /// between.
    pub span: usize,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
    /// Where it sits in the height of its line.
    pub align: PlaceholderVerticalAlign,
}

// The glyph a line keeps the room of a placeholder with: the one fonts name
// for a deleted glyph, which no font draws and no text holds.
pub(crate) const PLACEHOLDER_GLYPH: GlyphId = GlyphId(0xFFFF);

impl PlaceholderBox {
    // The extent of a line of a font of `extent` that holds the box, as
    // Compose's `PlaceholderSpan` widens the font's whole device pixels.
    pub(crate) fn line_extent(&self, extent: FontExtent, grid: f32) -> FontExtent {
        let (mut ascent, mut descent) = whole_extent(extent, grid);
        let height = self.pixel_height(grid);
        let missing = (height - ascent - descent).max(0.0);
        match self.align {
            PlaceholderVerticalAlign::AboveBaseline => ascent = ascent.max(height),
            PlaceholderVerticalAlign::Top | PlaceholderVerticalAlign::TextTop => descent += missing,
            PlaceholderVerticalAlign::Bottom | PlaceholderVerticalAlign::TextBottom => {
                ascent += missing;
            }
            PlaceholderVerticalAlign::Center | PlaceholderVerticalAlign::TextCenter => {
                let above = whole::floor(missing / 2.0);
                ascent += above;
                descent += missing - above;
            }
        }
        FontExtent::new(ascent / grid, descent / grid, extent.line_gap)
    }

    // Where the box's top is in a line from `top` to `bottom` with its
    // baseline at `baseline`, for text in a font of `extent`.
    pub(crate) fn top_in_line(
        &self,
        (top, baseline, bottom): (f32, f32, f32),
        extent: FontExtent,
        grid: f32,
    ) -> f32 {
        let (ascent, descent) = whole_extent(extent, grid);
        let (ascent, descent) = (ascent / grid, descent / grid);
        let height = self.pixel_height(grid) / grid;
        match self.align {
            PlaceholderVerticalAlign::AboveBaseline => baseline - height,
            PlaceholderVerticalAlign::Top => top,
            PlaceholderVerticalAlign::Bottom => bottom - height,
            PlaceholderVerticalAlign::Center => (top + bottom - height) / 2.0,
            PlaceholderVerticalAlign::TextTop => baseline - ascent,
            PlaceholderVerticalAlign::TextBottom => baseline + descent - height,
            PlaceholderVerticalAlign::TextCenter => baseline + (descent - ascent - height) / 2.0,
        }
    }

    fn pixel_height(&self, grid: f32) -> f32 {
        whole::ceil(self.height * grid)
    }
}

// The ascent and the descent of a font in whole device pixels, as Android's
// `Paint.getFontMetricsInt()` rounds them.
fn whole_extent(extent: FontExtent, grid: f32) -> (f32, f32) {
    (
        whole::round(extent.ascent * grid),
        whole::round(extent.descent * grid),
    )
}
