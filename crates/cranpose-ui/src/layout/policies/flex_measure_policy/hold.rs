use cranpose_ui_layout::{Axis, AxisHold, BoundRange, Constraints, ConstraintsHold};

use super::{FlexMeasurePolicy, direct::FlexSource};
use crate::layout::policies::empty_measure_policy::empty_layout_hold;

// The parent main-axis max range over which a held child keeps its size
// after `fixed_space` taken by the children before it, with `spacing`
// still fitting after it.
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
    if (max_main - fixed_space).max(0.0) - child_main < spacing {
        return None;
    }
    child_max
        .outset(fixed_space)
        .intersect(BoundRange::from(fixed_space + child_main + spacing))
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "flex measurement hold lives in hold.rs"
)]
impl FlexMeasurePolicy {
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
        let mut main = BoundRange::ANY;
        let mut cross = BoundRange::ANY;
        let mut fixed_space = 0.0_f32;
        let mut total_main = 0.0_f32;
        let mut cross_size = 0.0_f32;
        let count = measurables.len();
        for index in 0..count {
            if measurables.flex_parent_data(index).has_weight() {
                return None;
            }
            let (child, hold) = measurables.measured_hold(index)?;
            let (main_hold, cross_hold) = match self.axis {
                Axis::Horizontal => (hold.width, hold.height),
                Axis::Vertical => (hold.height, hold.width),
            };
            let child_main = self.get_main_axis_size(child.width, child.height);
            main = main.intersect(child_main_range(
                main_hold.max,
                max_main,
                fixed_space,
                child_main,
                spacing,
            )?)?;
            cross = cross.intersect(cross_hold.max)?;
            fixed_space += child_main + spacing;
            total_main += child_main;
            cross_size = cross_size.max(self.get_cross_axis_size(child.width, child.height));
        }
        total_main += spacing * (count - 1) as f32;
        let size_main = self.get_main_axis_size(size.width, size.height);
        let size_cross = self.get_cross_axis_size(size.width, size.height);
        // Bounds that cut or stretched the layout size it from themselves.
        if size_main != total_main || size_cross != cross_size {
            return None;
        }
        let main = AxisHold {
            min: BoundRange::up_to(size_main),
            max: main.intersect(BoundRange::from(size_main))?,
        };
        let cross = AxisHold {
            min: BoundRange::up_to(size_cross),
            max: cross.intersect(BoundRange::from(size_cross))?,
        };
        Some(match self.axis {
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
}
