use cranpose_ui_layout::round_to_px;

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
    fn of(self, measurable: MeasurableRef<'_>, available: f32) -> f32 {
        match self {
            Self::MinWidth => measurable.min_intrinsic_width(available),
            Self::MaxWidth => measurable.max_intrinsic_width(available),
            Self::MinHeight => measurable.min_intrinsic_height(available),
            Self::MaxHeight => measurable.max_intrinsic_height(available),
        }
    }
}

// The weight of a child that shares the main axis by weight.
fn child_weight(measurable: MeasurableRef<'_>) -> Option<f32> {
    let data = measurable.flex_parent_data();
    data.has_weight().then_some(data.weight)
}

impl FlexMeasurePolicy {
    // Compose's intrinsic size along the main axis: the sizes `main_axis`
    // gives of the unweighted children, the space in which each weighted
    // child gets its own size, and the spacing.
    #[inline(never)]
    pub(super) fn intrinsic_main_size(
        &self,
        measurables: Measurables<'_>,
        cross_available: f32,
        main_axis: ChildIntrinsic,
    ) -> f32 {
        if measurables.is_empty() {
            return 0.0;
        }
        let mut fixed_space = 0.0_f32;
        let mut weight_unit = 0.0_f32;
        let mut total_weight = 0.0_f32;
        for measurable in measurables {
            let size = main_axis.of(measurable, cross_available);
            match child_weight(measurable) {
                Some(weight) => {
                    total_weight += weight;
                    weight_unit = weight_unit.max(round_to_px(size / weight, self.density));
                }
                None => fixed_space += size,
            }
        }
        round_to_px(weight_unit * total_weight, self.density)
            + fixed_space
            + self.spacing() * (measurables.len() - 1) as f32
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
    ) -> f32 {
        if measurables.is_empty() {
            return 0.0;
        }
        let mut fixed_space = (self.spacing() * (measurables.len() - 1) as f32).min(main_available);
        let mut cross = 0.0_f32;
        let mut total_weight = 0.0_f32;
        for measurable in measurables {
            if let Some(weight) = child_weight(measurable) {
                total_weight += weight;
                continue;
            }
            let space = main_axis
                .of(measurable, f32::INFINITY)
                .min((main_available - fixed_space).max(0.0));
            fixed_space += space;
            cross = cross.max(cross_axis.of(measurable, space));
        }
        if total_weight == 0.0 {
            return cross;
        }
        let weight_unit = if main_available.is_finite() {
            round_to_px(
                (main_available - fixed_space).max(0.0) / total_weight,
                self.density,
            )
        } else {
            f32::INFINITY
        };
        for measurable in measurables {
            if let Some(weight) = child_weight(measurable) {
                cross = cross.max(
                    cross_axis.of(measurable, round_to_px(weight_unit * weight, self.density)),
                );
            }
        }
        cross
    }
}
