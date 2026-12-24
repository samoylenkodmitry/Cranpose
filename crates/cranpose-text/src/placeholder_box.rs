use cranpose_ui_graphics::whole;

use crate::{line_box::FontExtent, placeholder::PlaceholderVerticalAlign};

// A `Placeholder` with its sizes in pixels, in a paragraph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlaceholderBox {
    // The span it takes the place of, whose text is U+FFFC, the object
    // replacement character, and what follows it with no line break between.
    pub(crate) span: usize,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) align: PlaceholderVerticalAlign,
}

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
