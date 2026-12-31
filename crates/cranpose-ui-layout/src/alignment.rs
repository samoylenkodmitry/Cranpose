//! Alignment utilities for positioning content

use cranpose_ui_graphics::{float::is_finite_positive, whole};

use crate::pixels::{from_px, to_whole_px};

/// Compose's `BiasAlignment`: the offset that puts `child` at `bias` of
/// `available` (-1 the start, 0 the middle, 1 the end), on a whole device
/// pixel of `density` as Kotlin's `roundToInt` rounds it, and before the
/// start when the child is the larger.
#[inline]
pub fn bias_offset(bias: f32, available: f32, child: f32, density: f32) -> f32 {
    if !is_finite_positive(density) {
        return (available - child) / 2.0 * (1.0 + bias);
    }
    if available.is_finite()
        && ((bias.to_bits() == (-1.0_f32).to_bits() && child.is_finite())
            || (available.to_bits() == child.to_bits() && bias.is_finite()))
    {
        return 0.0;
    }
    // Snap both extents to whole device pixels before subtracting so an odd
    // pixel difference halved at a fractional density (such as 1.75) stays an
    // exact `.5` instead of losing a ULP and flooring down.
    if density.to_bits() == 1.0_f32.to_bits() {
        let available_px = whole::floor(available + 0.5);
        let child_px = whole::floor(child + 0.5);
        return whole::floor((available_px - child_px) * 0.5 * (1.0 + bias) + 0.5);
    }
    let available_px = to_whole_px(available, density);
    let child_px = to_whole_px(child, density);
    from_px(
        whole::floor((available_px - child_px) * 0.5 * (1.0 + bias) + 0.5),
        density,
    )
}

/// Alignment across both axes used for positioning content within a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alignment {
    /// Horizontal alignment component.
    pub horizontal: HorizontalAlignment,
    /// Vertical alignment component.
    pub vertical: VerticalAlignment,
}

impl Alignment {
    /// Creates a new [`Alignment`] from explicit horizontal and vertical components.
    pub const fn new(horizontal: HorizontalAlignment, vertical: VerticalAlignment) -> Self {
        Self {
            horizontal,
            vertical,
        }
    }

    /// Align children to the top-start corner.
    pub const TOP_START: Self = Self::new(HorizontalAlignment::Start, VerticalAlignment::Top);

    /// Align children to the middle of the top edge.
    pub const TOP_CENTER: Self = Self::new(
        HorizontalAlignment::CenterHorizontally,
        VerticalAlignment::Top,
    );

    /// Align children to the top-end corner.
    pub const TOP_END: Self = Self::new(HorizontalAlignment::End, VerticalAlignment::Top);

    /// Align children to the middle of the start edge.
    pub const CENTER_START: Self = Self::new(
        HorizontalAlignment::Start,
        VerticalAlignment::CenterVertically,
    );

    /// Align children to the center of the parent.
    pub const CENTER: Self = Self::new(
        HorizontalAlignment::CenterHorizontally,
        VerticalAlignment::CenterVertically,
    );

    /// Align children to the middle of the end edge.
    pub const CENTER_END: Self = Self::new(
        HorizontalAlignment::End,
        VerticalAlignment::CenterVertically,
    );

    /// Align children to the bottom-start corner.
    pub const BOTTOM_START: Self = Self::new(HorizontalAlignment::Start, VerticalAlignment::Bottom);

    /// Align children to the middle of the bottom edge.
    pub const BOTTOM_CENTER: Self = Self::new(
        HorizontalAlignment::CenterHorizontally,
        VerticalAlignment::Bottom,
    );

    /// Align children to the bottom-end corner.
    pub const BOTTOM_END: Self = Self::new(HorizontalAlignment::End, VerticalAlignment::Bottom);
}

/// Alignment along the horizontal axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HorizontalAlignment {
    /// Align children to the leading edge.
    Start,
    /// Align children to the horizontal center.
    CenterHorizontally,
    /// Align children to the trailing edge.
    End,
}

impl HorizontalAlignment {
    /// Compose's bias for this alignment: -1 the start, 0 the middle, 1 the end.
    pub fn bias(&self) -> f32 {
        match self {
            Self::Start => -1.0,
            Self::CenterHorizontally => 0.0,
            Self::End => 1.0,
        }
    }

    /// The offset of a `child` wide in `available` width, on the device
    /// pixel grid of `density`: see [`bias_offset`].
    pub fn align(&self, available: f32, child: f32, density: f32) -> f32 {
        bias_offset(self.bias(), available, child, density)
    }
}

/// Alignment along the vertical axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalAlignment {
    /// Align children to the top edge.
    Top,
    /// Align children to the vertical center.
    CenterVertically,
    /// Align children to the bottom edge.
    Bottom,
}

impl VerticalAlignment {
    /// Compose's bias for this alignment: -1 the top, 0 the middle, 1 the bottom.
    pub fn bias(&self) -> f32 {
        match self {
            Self::Top => -1.0,
            Self::CenterVertically => 0.0,
            Self::Bottom => 1.0,
        }
    }

    /// The offset of a `child` tall in `available` height, on the device
    /// pixel grid of `density`: see [`bias_offset`].
    pub fn align(&self, available: f32, child: f32, density: f32) -> f32 {
        bias_offset(self.bias(), available, child, density)
    }
}

#[cfg(test)]
#[path = "tests/alignment_tests.rs"]
mod tests;
