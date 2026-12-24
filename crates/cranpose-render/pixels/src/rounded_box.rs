//! A rect with round corners, in device pixels.

use cranpose_render_common::shape_sdf;
use cranpose_ui_graphics::{CornerRadii, Point, Rect};

use crate::{draw::ClipBounds, style::point_in_resolved_rounded_rect};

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

    // Whether the box holds the centre of every pixel of `bounds`: being
    // convex, it does when it holds those of the corner pixels.
    pub(crate) fn holds_pixels(&self, bounds: ClipBounds) -> bool {
        let Self { rect, radii } = self;
        let (left, right) = (bounds.min_x as f32 + 0.5, bounds.max_x as f32 - 0.5);
        let (top, bottom) = (bounds.min_y as f32 + 0.5, bounds.max_y as f32 - 0.5);
        let (from_left, from_right) = (left - rect.x, rect.x + rect.width - right);
        let (from_top, from_bottom) = (top - rect.y, rect.y + rect.height - bottom);
        // Between the corners on either axis no corner needs a test.
        let between_columns = from_left >= radii.top_left.max(radii.bottom_left)
            && from_right >= radii.top_right.max(radii.bottom_right);
        if between_columns {
            return from_top >= 0.0 && from_bottom >= 0.0;
        }
        let between_rows = from_top >= radii.top_left.max(radii.top_right)
            && from_bottom >= radii.bottom_left.max(radii.bottom_right);
        if between_rows {
            return from_left >= 0.0 && from_right >= 0.0;
        }
        [(left, top), (right, top), (left, bottom), (right, bottom)]
            .into_iter()
            .all(|(x, y)| point_in_resolved_rounded_rect(x, y, *rect, radii))
    }
}
