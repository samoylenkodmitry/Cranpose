use cranpose_ui_layout::{BoundRange, HeldIntrinsic, IntrinsicKind, round_to_px};

use super::FlexMeasurePolicy;
use crate::layout::core::{MeasurableRef, Measurables};

#[derive(Clone, Copy)]
pub(super) enum ChildIntrinsic {
    MinWidth,
    MaxWidth,
    MinHeight,
    MaxHeight,
}

impl ChildIntrinsic {
    #[inline]
    fn query(self, available: f32) -> IntrinsicKind {
        match self {
            Self::MinWidth => IntrinsicKind::MinWidth(available),
            Self::MaxWidth => IntrinsicKind::MaxWidth(available),
            Self::MinHeight => IntrinsicKind::MinHeight(available),
            Self::MaxHeight => IntrinsicKind::MaxHeight(available),
        }
    }

    #[inline]
    fn of(self, measurable: MeasurableRef<'_>, available: f32) -> f32 {
        match self {
            Self::MinWidth => measurable.min_intrinsic_width(available),
            Self::MaxWidth => measurable.max_intrinsic_width(available),
            Self::MinHeight => measurable.min_intrinsic_height(available),
            Self::MaxHeight => measurable.max_intrinsic_height(available),
        }
    }

    #[inline]
    fn range_of(self, measurable: MeasurableRef<'_>, available: f32) -> HeldIntrinsic {
        measurable.intrinsic_range(self.query(available))
    }
}

// The weight of a child that shares the main axis by weight.
fn child_weight(measurable: MeasurableRef<'_>) -> Option<f32> {
    let data = measurable.flex_parent_data();
    data.has_weight().then_some(data.weight)
}

#[inline]
fn is_pos_inf(value: f32) -> bool {
    value.to_bits() == f32::INFINITY.to_bits()
}

impl FlexMeasurePolicy {
    // Shared weighted intrinsic share formula: both `intrinsic_cross_size` and
    // its monotonicity range verifier call these two helpers so they cannot diverge.
    #[inline]
    fn intrinsic_weight_unit(
        &self,
        main_available: f32,
        fixed_space: f32,
        total_weight: f32,
    ) -> f32 {
        if main_available.is_finite() {
            round_to_px(
                (main_available - fixed_space).max(0.0) / total_weight,
                self.density,
            )
        } else {
            f32::INFINITY
        }
    }

    #[inline]
    fn intrinsic_weighted_child_space(&self, weight_unit: f32, weight: f32) -> f32 {
        round_to_px(weight_unit * weight, self.density)
    }

    // Main-axis bounds over which a weighted child receives a share inside
    // `child_range`, verified at both endpoints using the exact share function.
    fn weighted_child_main_range(
        &self,
        (fixed_space, raw_fixed_hi): (f32, f32),
        (total_weight, weight): (f32, f32),
        child_range: BoundRange,
    ) -> Option<BoundRange> {
        let inv_d = 1.0 / self.density;
        let low = if child_range.low <= 0.0 {
            raw_fixed_hi
        } else {
            let est = fixed_space + ((child_range.low + inv_d) / weight + inv_d) * total_weight;
            est.max(raw_fixed_hi)
        };
        let high = if is_pos_inf(child_range.high) {
            f32::INFINITY
        } else {
            fixed_space + ((child_range.high - inv_d) / weight - inv_d) * total_weight
        };
        if !low.is_finite() || low > high {
            return None;
        }
        let low_unit = self.intrinsic_weight_unit(low, fixed_space, total_weight);
        if self.intrinsic_weighted_child_space(low_unit, weight) < child_range.low {
            return None;
        }
        if !is_pos_inf(high) {
            if !high.is_finite() {
                return None;
            }
            let high_unit = self.intrinsic_weight_unit(high, fixed_space, total_weight);
            if self.intrinsic_weighted_child_space(high_unit, weight) > child_range.high {
                return None;
            }
        }
        Some(BoundRange { low, high })
    }

    // Compose's intrinsic size along the main axis: the sizes `main_axis`
    // gives of the unweighted children, the space in which each weighted
    // child gets its own size, and the spacing.
    #[inline(never)]
    pub(super) fn intrinsic_main_size(
        &self,
        measurables: Measurables<'_>,
        cross_available: f32,
        main_axis: ChildIntrinsic,
    ) -> HeldIntrinsic {
        if measurables.is_empty() {
            return HeldIntrinsic::any(0.0);
        }
        let mut fixed_space = 0.0_f32;
        let mut weight_unit = 0.0_f32;
        let mut total_weight = 0.0_f32;
        let mut range = Some(BoundRange::ANY);
        for measurable in measurables {
            let held = main_axis.range_of(measurable, cross_available);
            range = range.and_then(|current| current.intersect(held.range));
            match child_weight(measurable) {
                Some(weight) => {
                    total_weight += weight;
                    weight_unit = weight_unit.max(round_to_px(held.size / weight, self.density));
                }
                None => fixed_space += held.size,
            }
        }
        let size = round_to_px(weight_unit * total_weight, self.density)
            + fixed_space
            + self.spacing() * (measurables.len() - 1) as f32;
        let range = range
            .filter(|r| r.contains(cross_available))
            .unwrap_or_else(|| BoundRange::exactly(cross_available));
        HeldIntrinsic { size, range }
    }

    // Compose's intrinsic size across the main axis, in `main_available`
    // main-axis space: each unweighted child asks for the main-axis size
    // `main_axis` gives it, up to what the children before it leave, and
    // the weighted children share the rest. `cross_axis` gives a child's
    // cross size in the main-axis space it gets.
    #[inline(never)]
    pub(super) fn intrinsic_cross_size(
        &self,
        measurables: Measurables<'_>,
        main_available: f32,
        main_axis: ChildIntrinsic,
        cross_axis: ChildIntrinsic,
    ) -> HeldIntrinsic {
        if measurables.is_empty() {
            return HeldIntrinsic::any(0.0);
        }
        let spacing = self.spacing() * (measurables.len() - 1) as f32;
        let mut fixed_space = spacing.min(main_available);
        let mut raw_fixed_hi = spacing;
        let mut unweighted_unclamped = main_available >= spacing;
        let mut cross = 0.0_f32;
        let mut total_weight = 0.0_f32;
        for measurable in measurables {
            if let Some(weight) = child_weight(measurable) {
                total_weight += weight;
                continue;
            }
            let mw = main_axis.of(measurable, f32::INFINITY);
            let space = mw.min((main_available - fixed_space).max(0.0));
            if !mw.is_finite() || mw < 0.0 || space.to_bits() != mw.to_bits() {
                unweighted_unclamped = false;
            } else if mw > 0.0 {
                raw_fixed_hi = (fixed_space + mw).next_up().max(raw_fixed_hi);
            }
            fixed_space += space;
            cross = cross.max(cross_axis.of(measurable, space));
        }
        if total_weight <= 0.0 {
            let range = if unweighted_unclamped && raw_fixed_hi <= main_available {
                BoundRange::from(raw_fixed_hi)
            } else {
                BoundRange::exactly(main_available)
            };
            return HeldIntrinsic { size: cross, range };
        }
        let weight_unit = self.intrinsic_weight_unit(main_available, fixed_space, total_weight);
        let mut range = if unweighted_unclamped
            && cranpose_ui_graphics::float::is_finite_positive(self.density)
        {
            Some(BoundRange::from(raw_fixed_hi))
        } else {
            None
        };
        for measurable in measurables {
            if let Some(weight) = child_weight(measurable) {
                let child_space = self.intrinsic_weighted_child_space(weight_unit, weight);
                let held = cross_axis.range_of(measurable, child_space);
                cross = cross.max(held.size);
                range = range.and_then(|current| {
                    let child_bounds = self.weighted_child_main_range(
                        (fixed_space, raw_fixed_hi),
                        (total_weight, weight),
                        held.range,
                    )?;
                    current.intersect(child_bounds)
                });
            }
        }
        let range = range
            .filter(|r| r.contains(main_available))
            .unwrap_or_else(|| BoundRange::exactly(main_available));
        HeldIntrinsic { size: cross, range }
    }
}
