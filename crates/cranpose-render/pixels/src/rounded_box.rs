//! A rect with round corners, in device pixels.

use std::ops::Range;

use cranpose_render_common::{layer_shadow::places_held, shape_sdf};
use cranpose_ui_graphics::{CornerRadii, Point, Rect};

use crate::draw::{ClipBounds, rounded_holds};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoundedBox {
    pub rect: Rect,
    pub radii: CornerRadii,
}

impl RoundedBox {
    pub(crate) fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            rect: self.rect.translate(dx, dy),
            ..self
        }
    }

    // How much of the pixel centred at `x`, `y` the box covers.
    pub(crate) fn coverage(&self, x: f32, y: f32) -> f32 {
        let half = (self.rect.width * 0.5, self.rect.height * 0.5);
        let from_center = Point::new(x - self.rect.x - half.0, y - self.rect.y - half.1);
        let radii = [
            self.radii.top_left,
            self.radii.top_right,
            self.radii.bottom_left,
            self.radii.bottom_right,
        ];
        shape_sdf::coverage_for_distance(shape_sdf::sdf_rounded_rect(from_center, half, radii))
    }

    // Whether the box covers no pixel of a row whose centres lie at `y`.
    pub(crate) fn misses_row(&self, y: f32) -> bool {
        y <= self.rect.y - 0.5 || y >= self.rect.y + self.rect.height + 0.5
    }

    // The places of the pixels that the box covers whole, among `len` pixels
    // from the column `first` on whose centres lie at `y`.
    pub(crate) fn whole_places(&self, first: i32, len: usize, y: f32) -> Range<usize> {
        let half = self.rect.width * 0.5;
        places_held(first, len, self.rect.x + half, half - 0.5, |x| {
            self.coverage(x, y) >= 1.0
        })
    }

    // What a row whose centres lie at `y` gives the coverage besides x: none
    // along the box's upright sides, where every row takes the same.
    pub(crate) fn row_key(&self, y: f32) -> Option<u32> {
        let radii = &self.radii;
        let above = y - self.rect.y;
        let below = self.rect.y + self.rect.height - y;
        let upright = above >= radii.top_left.max(radii.top_right).max(0.5)
            && below >= radii.bottom_left.max(radii.bottom_right).max(0.5);
        (!upright).then(|| y.to_bits())
    }

    // Whether the box covers every pixel of `bounds` whole.
    pub(crate) fn holds_pixels(&self, bounds: ClipBounds) -> bool {
        rounded_holds(self.rect, &self.radii, bounds)
    }
}
