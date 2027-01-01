use cranpose_ui_graphics::float::at_least;
use cranpose_ui_layout::{Axis, AxisHold, BoundRange, Constraints, ConstraintsHold};

use super::{FlexMeasurePolicy, direct::FlexSource};
use crate::{
    layout::policies::{
        empty_measure_policy::empty_layout_hold, spare_flex_lists::FlexMeasuredChild,
    },
    widgets::nodes::MeasuredHold,
};

// The parent main-axis max range over which a held child keeps its size
// after `fixed_space` taken by the children before it, with `spacing`
// still fitting after it, when `max_main` is finite.
#[inline]
fn child_main_range_bounded(
    child_max: BoundRange,
    max_main: f32,
    fixed_space: f32,
    child_main: f32,
    spacing: f32,
) -> Option<BoundRange> {
    if at_least(max_main - fixed_space, 0.0) - child_main < spacing {
        return None;
    }
    child_max
        .outset(fixed_space)
        .intersect(BoundRange::from(fixed_space + child_main + spacing))
}

#[inline]
fn child_main_range(
    child_max: BoundRange,
    max_main: f32,
    fixed_space: f32,
    child_main: f32,
    spacing: f32,
) -> Option<BoundRange> {
    if !max_main.is_finite() {
        return child_max
            .contains(f32::INFINITY)
            .then_some(BoundRange::exactly(f32::INFINITY));
    }
    child_main_range_bounded(child_max, max_main, fixed_space, child_main, spacing)
}

struct HoldAccum {
    main: BoundRange,
    cross: BoundRange,
    fixed_space: f32,
}

impl HoldAccum {
    fn new() -> Self {
        Self {
            main: BoundRange::ANY,
            cross: BoundRange::ANY,
            fixed_space: 0.0,
        }
    }

    #[inline]
    fn step(
        &mut self,
        axis: Axis,
        (max_w, max_h): (BoundRange, BoundRange),
        (max_main, child_main): (f32, f32),
        (spacing, spacing_after): (f32, f32),
    ) -> bool {
        let (main_max, cross_max) = match axis {
            Axis::Horizontal => (max_w, max_h),
            Axis::Vertical => (max_h, max_w),
        };
        let Some(range) = child_main_range(
            main_max,
            max_main,
            self.fixed_space,
            child_main,
            spacing_after,
        ) else {
            return false;
        };
        let Some(main) = self.main.intersect(range) else {
            return false;
        };
        let Some(cross) = self.cross.intersect(cross_max) else {
            return false;
        };
        self.main = main;
        self.cross = cross;
        self.fixed_space += child_main + spacing;
        true
    }

    fn finish(
        self,
        policy: &FlexMeasurePolicy,
        size: crate::modifier::Size,
    ) -> Option<ConstraintsHold> {
        let size_main = policy.get_main_axis_size(size.width, size.height);
        let size_cross = policy.get_cross_axis_size(size.width, size.height);
        let main = AxisHold {
            min: BoundRange::up_to(size_main),
            max: self.main.intersect(BoundRange::from(size_main))?,
        };
        let cross = AxisHold {
            min: BoundRange::up_to(size_cross),
            max: self.cross.intersect(BoundRange::from(size_cross))?,
        };
        Some(match policy.axis {
            Axis::Horizontal => ConstraintsHold {
                width: main,
                height: cross,
            },
            Axis::Vertical => ConstraintsHold {
                width: cross,
                height: main,
            },
        })
    }

    #[inline]
    fn finish_measured(
        self,
        policy: &FlexMeasurePolicy,
        size: crate::modifier::Size,
    ) -> MeasuredHold {
        let size_main = policy.get_main_axis_size(size.width, size.height);
        let size_cross = policy.get_cross_axis_size(size.width, size.height);
        if self.main.low <= size_main
            && self.main.high.to_bits() == f32::INFINITY.to_bits()
            && self.cross.low <= size_cross
            && self.cross.high.to_bits() == f32::INFINITY.to_bits()
        {
            return MeasuredHold::Sized;
        }
        self.finish_general(policy, size)
    }

    #[cold]
    #[inline(never)]
    fn finish_general(
        self,
        policy: &FlexMeasurePolicy,
        size: crate::modifier::Size,
    ) -> MeasuredHold {
        MeasuredHold::from_option(self.finish(policy, size))
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "flex measurement hold lives in hold.rs"
)]
impl FlexMeasurePolicy {
    #[cfg(not(target_os = "espidf"))]
    #[cold]
    #[inline(never)]
    pub(super) fn measure_hold_for_two(
        &self,
        ranges: [(BoundRange, BoundRange); 2],
        main_sizes: [f32; 2],
        (max_main, spacing): (f32, f32),
        size: crate::modifier::Size,
    ) -> MeasuredHold {
        let mut accum = HoldAccum::new();
        if !accum.step(
            self.axis,
            ranges[0],
            (max_main, main_sizes[0]),
            (spacing, spacing),
        ) {
            return MeasuredHold::None;
        }
        if !accum.step(
            self.axis,
            ranges[1],
            (max_main, main_sizes[1]),
            (spacing, 0.0),
        ) {
            return MeasuredHold::None;
        }
        accum.finish_measured(self, size)
    }

    pub(super) fn measure_hold_for_unweighted<S: FlexSource>(
        &self,
        measurables: S,
        children: &[FlexMeasuredChild],
        max_main: f32,
        spacing: f32,
        size: crate::modifier::Size,
    ) -> MeasuredHold {
        let size_main = self.get_main_axis_size(size.width, size.height);
        let size_cross = self.get_cross_axis_size(size.width, size.height);
        if max_main.is_finite() && max_main >= 0.0 && spacing >= 0.0 && size_main.is_finite() {
            let last = children.len().saturating_sub(1);
            let mut fixed_space = 0.0_f32;
            let mut all_sized = true;
            for (index, child) in children.iter().enumerate() {
                if !measurables.has_sized_hold(index)
                    || !(child.main >= 0.0 && child.main.is_finite())
                    || !(child.cross >= 0.0 && child.cross <= size_cross)
                {
                    all_sized = false;
                    break;
                }
                let spacing_after = if index < last { spacing } else { 0.0 };
                if at_least(max_main - fixed_space, 0.0) - child.main < spacing_after {
                    return MeasuredHold::None;
                }
                let child_end = fixed_space + child.main;
                if (child.main > 0.0 && fixed_space > 0.0 && (child_end - fixed_space) < child.main)
                    || child_end + spacing_after > size_main
                {
                    all_sized = false;
                    break;
                }
                if index < last {
                    fixed_space += child.main + spacing;
                }
            }
            if all_sized {
                return MeasuredHold::Sized;
            }
        }
        self.measure_hold_for_unweighted_general(measurables, children, max_main, spacing, size)
    }

    #[cold]
    #[inline(never)]
    fn measure_hold_for_unweighted_general<S: FlexSource>(
        &self,
        measurables: S,
        children: &[FlexMeasuredChild],
        max_main: f32,
        spacing: f32,
        size: crate::modifier::Size,
    ) -> MeasuredHold {
        let main_bounded = max_main.is_finite();
        let mut accum = HoldAccum::new();
        let last = children.len().saturating_sub(1);
        for (index, child) in children.iter().enumerate() {
            let Some(max_ranges) = measurables.measured_max_ranges(index) else {
                return MeasuredHold::None;
            };
            let spacing_after = if index < last { spacing } else { 0.0 };
            let (main_max, cross_max) = match self.axis {
                Axis::Horizontal => max_ranges,
                Axis::Vertical => (max_ranges.1, max_ranges.0),
            };
            let Some(range) = (if main_bounded {
                child_main_range_bounded(
                    main_max,
                    max_main,
                    accum.fixed_space,
                    child.main,
                    spacing_after,
                )
            } else {
                main_max
                    .contains(f32::INFINITY)
                    .then_some(BoundRange::exactly(f32::INFINITY))
            }) else {
                return MeasuredHold::None;
            };
            let Some(main) = accum.main.intersect(range) else {
                return MeasuredHold::None;
            };
            let Some(cross) = accum.cross.intersect(cross_max) else {
                return MeasuredHold::None;
            };
            accum.main = main;
            accum.cross = cross;
            if index < last {
                accum.fixed_space += child.main + spacing;
            }
        }
        accum.finish_measured(self, size)
    }

    pub(super) fn measure_hold_for<S: FlexSource>(
        &self,
        measurables: S,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<ConstraintsHold> {
        if measurables.is_empty() {
            return empty_layout_hold(constraints, size);
        }
        let (_, max_main, _, _) = self.get_axis_constraints(constraints);
        let spacing = self.spacing();
        let mut accum = HoldAccum::new();
        let mut total_main = 0.0_f32;
        let mut cross_size = 0.0_f32;
        let count = measurables.len();
        let last = count.saturating_sub(1);
        for index in 0..count {
            if measurables.flex_parent_data(index).has_weight() {
                return None;
            }
            let (child, hold) = measurables.measured_hold(index)?;
            let child_main = self.get_main_axis_size(child.width, child.height);
            let spacing_after = if index < last { spacing } else { 0.0 };
            if !accum.step(
                self.axis,
                (hold.width.max, hold.height.max),
                (max_main, child_main),
                (spacing, spacing_after),
            ) {
                return None;
            }
            total_main += child_main;
            cross_size = cross_size.max(self.get_cross_axis_size(child.width, child.height));
        }
        total_main += spacing * (count - 1) as f32;
        let size_main = self.get_main_axis_size(size.width, size.height);
        let size_cross = self.get_cross_axis_size(size.width, size.height);
        // Bounds that cut or stretched the layout size it from themselves.
        let actual = crate::modifier::Size {
            width: size_main,
            height: size_cross,
        };
        let natural = crate::modifier::Size {
            width: total_main,
            height: cross_size,
        };
        if actual != natural {
            return None;
        }
        accum.finish(self, size)
    }
}
