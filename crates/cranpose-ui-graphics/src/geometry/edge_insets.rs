use std::ops::AddAssign;

use super::{Rect, Size};

/// Padding values for each edge of a rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeInsets {
    /// Inset on the left edge, in logical pixels.
    pub left: f32,
    /// Inset on the top edge, in logical pixels.
    pub top: f32,
    /// Inset on the right edge, in logical pixels.
    pub right: f32,
    /// Inset on the bottom edge, in logical pixels.
    pub bottom: f32,
}

impl EdgeInsets {
    /// Creates insets with `all` on every edge.
    pub const fn uniform(all: f32) -> Self {
        Self {
            left: all,
            top: all,
            right: all,
            bottom: all,
        }
    }

    /// Creates insets with `horizontal` on the left and right and 0.0 on the top and bottom.
    pub const fn horizontal(horizontal: f32) -> Self {
        Self::symmetric(horizontal, 0.0)
    }

    /// Creates insets with `vertical` on the top and bottom and 0.0 on the left and right.
    pub const fn vertical(vertical: f32) -> Self {
        Self::symmetric(0.0, vertical)
    }

    /// Creates insets with `horizontal` on the left and right and `vertical` on the top and bottom.
    pub const fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self {
            left: horizontal,
            right: horizontal,
            top: vertical,
            bottom: vertical,
        }
    }

    /// Creates insets from separate left, top, right and bottom values.
    pub const fn from_components(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Whether all four insets are 0.0.
    pub fn is_zero(&self) -> bool {
        self.left == 0.0 && self.top == 0.0 && self.right == 0.0 && self.bottom == 0.0
    }

    /// The sum of the left and right insets.
    pub fn horizontal_sum(&self) -> f32 {
        self.left + self.right
    }

    /// The sum of the top and bottom insets.
    pub fn vertical_sum(&self) -> f32 {
        self.top + self.bottom
    }

    /// The part of a `size` rect these insets leave, at the leading insets;
    /// it never shrinks below zero.
    pub fn inset_rect(&self, size: Size) -> Rect {
        Rect {
            x: self.left,
            y: self.top,
            width: (size.width - self.horizontal_sum()).max(0.0),
            height: (size.height - self.vertical_sum()).max(0.0),
        }
    }
}

impl AddAssign for EdgeInsets {
    fn add_assign(&mut self, rhs: Self) {
        self.left += rhs.left;
        self.top += rhs.top;
        self.right += rhs.right;
        self.bottom += rhs.bottom;
    }
}
