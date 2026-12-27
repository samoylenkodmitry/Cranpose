use cranpose_ui_graphics::{float::is_finite_positive, whole};

use super::FlexMeasuredChild;

// Compose's weight distribution in whole device pixels: each weighted
// child's share of the remaining space rounded half up, and the pixels
// that rounding gained or lost handed back one per child from the first.
pub(super) struct WeightShares {
    density: f32,
    unit_px: f32,
    remainder_px: f32,
}

impl WeightShares {
    pub(super) fn from_children(
        remaining: f32,
        total_weight: f32,
        children: &[FlexMeasuredChild],
        density: f32,
    ) -> Self {
        let density = if is_finite_positive(density) {
            density
        } else {
            1.0
        };
        let remaining_px = whole::round(remaining * density);
        let unit_px = if total_weight > 0.0 {
            remaining_px / total_weight
        } else {
            0.0
        };
        let rounded_px: f32 = children
            .iter()
            .filter_map(|child| child.weight.map(|weight| weight.value))
            .map(|weight| whole::floor(unit_px * weight + 0.5))
            .sum();
        Self {
            density,
            unit_px,
            remainder_px: remaining_px - rounded_px,
        }
    }

    // The main-axis size of the next weighted child, which weighs `weight`.
    pub(super) fn next_share(&mut self, weight: f32) -> f32 {
        let step = if self.remainder_px > 0.0 {
            1.0
        } else if self.remainder_px < 0.0 {
            -1.0
        } else {
            0.0
        };
        self.remainder_px -= step;
        (whole::floor(self.unit_px * weight + 0.5) + step).max(0.0) / self.density
    }
}
