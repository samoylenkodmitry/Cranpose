use cranpose_ui_graphics::whole;

use super::FlexMeasuredChild;

// Compose's weight distribution in whole device pixels: each weighted
// child's share of the remaining space rounded half up, and the pixels
// that rounding gained or lost handed back one per child from the first.
pub(crate) struct WeightShares {
    density: f32,
    unit_px: f32,
    remainder_px: f32,
}

impl WeightShares {
    #[cfg(test)]
    pub(crate) fn new(
        remaining: f32,
        weights: impl Iterator<Item = f32> + Clone,
        density: f32,
    ) -> Self {
        let total_weight: f32 = weights.clone().sum();
        Self::from_parts(remaining, total_weight, weights, density)
    }

    pub(super) fn from_children(
        remaining: f32,
        total_weight: f32,
        children: &[FlexMeasuredChild],
        density: f32,
    ) -> Self {
        Self::from_parts(
            remaining,
            total_weight,
            children
                .iter()
                .filter(|child| child.is_weighted())
                .map(|child| child.weight()),
            density,
        )
    }

    fn from_parts(
        remaining: f32,
        total_weight: f32,
        weights: impl Iterator<Item = f32>,
        density: f32,
    ) -> Self {
        let density = if density > 0.0 && density.is_finite() {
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
        let rounded_px: f32 = weights
            .map(|weight| whole::floor(unit_px * weight + 0.5))
            .sum();
        Self {
            density,
            unit_px,
            remainder_px: remaining_px - rounded_px,
        }
    }

    // The main-axis size of the next weighted child, which weighs `weight`.
    pub(crate) fn next_share(&mut self, weight: f32) -> f32 {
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
