use cranpose_ui_graphics::whole;
use cranpose_ui_layout::{
    Axis, Constraints, IntrinsicSize, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

use super::spare_flex_lists::{FlowChild, SpareFlow};
use crate::layout::core::{MeasurableRef, Measurables};

const SMALL_FLOW_CHILDREN: usize = 4;

/// MeasurePolicy for `FlowRow` and `FlowColumn`: children go along the main
/// axis and wrap onto the next line when the available length runs out
/// (Jetpack Compose `FlowRow`, `FlowColumn`).
///
/// - Children are measured with loose constraints (min = 0) capped at the
///   incoming max width and height, then packed along the main axis.
/// - A child that no longer fits on the current line starts a new line; a
///   child longer than the whole line gets a line of its own (and may
///   overflow, like Compose).
/// - `main_axis_spacing` separates children on the same line and
///   `cross_axis_spacing` separates lines; children align to the start of
///   their line.
/// - With an unbounded main axis everything stays on one line.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowMeasurePolicy {
    /// Which way children go before they wrap.
    pub axis: Axis,
    /// Gap between adjacent children on the same line, in dp.
    pub main_axis_spacing: f32,
    /// Gap between consecutive lines, in dp.
    pub cross_axis_spacing: f32,
    /// Which side the horizontal axis starts at.
    pub layout_direction: crate::LayoutDirection,
}

impl FlowMeasurePolicy {
    /// Creates a policy along `axis` with the given gaps in logical pixels.
    /// Negative gaps count as zero. The layout direction is left to right.
    pub fn new(axis: Axis, main_axis_spacing: f32, cross_axis_spacing: f32) -> Self {
        Self {
            axis,
            main_axis_spacing: main_axis_spacing.max(0.0),
            cross_axis_spacing: cross_axis_spacing.max(0.0),
            layout_direction: crate::LayoutDirection::Ltr,
        }
    }

    /// `(main, cross)` of a width and height, and back: the same swap.
    fn along(&self, width: f32, height: f32) -> (f32, f32) {
        match self.axis {
            Axis::Horizontal => (width, height),
            Axis::Vertical => (height, width),
        }
    }

    /// A child's intrinsic length along the main axis when the cross axis
    /// has `cross` room.
    fn main_intrinsic(
        &self,
        measurable: MeasurableRef<'_>,
        cross: f32,
        size: IntrinsicSize,
    ) -> f32 {
        match (self.axis, size) {
            (Axis::Horizontal, IntrinsicSize::Min) => measurable.min_intrinsic_width(cross),
            (Axis::Horizontal, IntrinsicSize::Max) => measurable.max_intrinsic_width(cross),
            (Axis::Vertical, IntrinsicSize::Min) => measurable.min_intrinsic_height(cross),
            (Axis::Vertical, IntrinsicSize::Max) => measurable.max_intrinsic_height(cross),
        }
    }

    /// A child's intrinsic length across the main axis when it takes `main`.
    fn cross_intrinsic(
        &self,
        measurable: MeasurableRef<'_>,
        main: f32,
        size: IntrinsicSize,
    ) -> f32 {
        match (self.axis, size) {
            (Axis::Horizontal, IntrinsicSize::Min) => measurable.min_intrinsic_height(main),
            (Axis::Horizontal, IntrinsicSize::Max) => measurable.max_intrinsic_height(main),
            (Axis::Vertical, IntrinsicSize::Min) => measurable.min_intrinsic_width(main),
            (Axis::Vertical, IntrinsicSize::Max) => measurable.max_intrinsic_width(main),
        }
    }

    /// The cross-axis length the children take when they wrap at
    /// `available_main`.
    fn wrapped_cross(
        &self,
        measurables: Measurables<'_>,
        available_main: f32,
        size: IntrinsicSize,
    ) -> f32 {
        let mut cursor = 0.0_f32;
        let mut line_start = 0.0_f32;
        let mut line_cross = 0.0_f32;

        for measurable in measurables {
            let child_main = self.main_intrinsic(measurable, f32::INFINITY, IntrinsicSize::Max);
            let child_cross = self.cross_intrinsic(measurable, child_main, size);

            if cursor > 0.0 && cursor + self.main_axis_spacing + child_main > available_main {
                line_start += line_cross + self.cross_axis_spacing;
                cursor = 0.0;
                line_cross = 0.0;
            }
            cursor += if cursor > 0.0 {
                self.main_axis_spacing + child_main
            } else {
                child_main
            };
            line_cross = line_cross.max(child_cross);
        }

        line_start + line_cross
    }

    /// The main-axis length of every child on one line.
    fn unwrapped_main(&self, measurables: Measurables<'_>, cross: f32) -> f32 {
        let total_spacing = self.main_axis_spacing * measurables.len().saturating_sub(1) as f32;
        measurables
            .iter()
            .map(|m| self.main_intrinsic(m, cross, IntrinsicSize::Max))
            .sum::<f32>()
            + total_spacing
    }

    /// The longest child's smallest main-axis length: a line each.
    fn narrowest_main(&self, measurables: Measurables<'_>, cross: f32) -> f32 {
        measurables
            .iter()
            .map(|m| self.main_intrinsic(m, cross, IntrinsicSize::Min))
            .fold(0.0, f32::max)
    }

    fn measure_children_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        children: &mut [FlowChild],
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        let child_constraints = Constraints {
            min_width: 0.0,
            max_width: constraints.max_width,
            min_height: 0.0,
            max_height: constraints.max_height,
        };
        let density = scope.density();
        let snapped = density > 0.0 && density.is_finite();
        let unit = density.to_bits() == 1.0_f32.to_bits();
        let to_px = |value: f32| {
            if !snapped {
                value
            } else if unit {
                whole::floor(value + 0.5)
            } else {
                whole::floor(value * density + 0.5)
            }
        };
        let from_px = |pixels: f32| {
            if !snapped || unit {
                pixels
            } else {
                pixels / density
            }
        };

        for (slot, measurable) in children.iter_mut().zip(measurables) {
            let placeable = measurable.measure(child_constraints);
            *slot = FlowChild {
                node_id: placeable.node_id(),
                width_px: to_px(placeable.width()),
                height_px: to_px(placeable.height()),
            };
        }

        let main_spacing = to_px(self.main_axis_spacing);
        let cross_spacing = to_px(self.cross_axis_spacing);
        let (max_main, _) = self.along(to_px(constraints.max_width), to_px(constraints.max_height));
        let mut cursor = 0.0_f32;
        let mut line_start = 0.0_f32;
        let mut line_cross = 0.0_f32;
        let mut longest_line = 0.0_f32;
        let is_rtl = self.layout_direction.is_rtl();

        placements.reserve(children.len());
        for child in children.iter() {
            let (child_main, child_cross) = self.along(child.width_px, child.height_px);

            if cursor > 0.0 && cursor + main_spacing + child_main > max_main {
                longest_line = longest_line.max(cursor);
                line_start += line_cross + cross_spacing;
                cursor = 0.0;
                line_cross = 0.0;
            }

            let main = if cursor > 0.0 {
                cursor + main_spacing
            } else {
                0.0
            };
            let (x_px, y_px) = self.along(main, line_start);
            let (x, y) = if is_rtl {
                (x_px, y_px)
            } else {
                (from_px(x_px), from_px(y_px))
            };
            placements.push(Placement::new(child.node_id, x, y, 0.0));

            cursor = main + child_main;
            line_cross = line_cross.max(child_cross);
        }
        longest_line = longest_line.max(cursor);

        let (width_px, height_px) = self.along(longest_line, line_start + line_cross);
        let width_px = width_px.clamp(to_px(constraints.min_width), to_px(constraints.max_width));
        let height_px =
            height_px.clamp(to_px(constraints.min_height), to_px(constraints.max_height));
        if is_rtl {
            for (placement, child) in placements.iter_mut().zip(children.iter()) {
                let x_px = self
                    .layout_direction
                    .place_x(placement.x, width_px, child.width_px);
                placement.x = from_px(x_px);
                placement.y = from_px(placement.y);
            }
        }
        crate::modifier::Size {
            width: from_px(width_px),
            height: from_px(height_px),
        }
        .into()
    }
}

impl MeasurePolicy for FlowMeasurePolicy {
    fn measure(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placements = Vec::new();
        let measurement = self.measure_into(scope, measurables, constraints, &mut placements);
        MeasureResult::new(measurement, placements)
    }

    fn measure_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        placements.clear();
        let num_children = measurables.len();
        if num_children == 0 {
            let (width, height) = constraints.constrain(0.0, 0.0);
            return crate::modifier::Size { width, height }.into();
        }
        if num_children <= SMALL_FLOW_CHILDREN {
            let mut stack = [FlowChild::ZERO; SMALL_FLOW_CHILDREN];
            return self.measure_children_into(
                scope,
                measurables,
                constraints,
                &mut stack[..num_children],
                placements,
            );
        }

        let mut children = SpareFlow::take();
        children.resize(num_children, FlowChild::ZERO);
        let measurement =
            self.measure_children_into(scope, measurables, constraints, &mut children, placements);
        SpareFlow::give(children);
        measurement
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.narrowest_main(measurables, height),
            Axis::Vertical => self.wrapped_cross(measurables, height, IntrinsicSize::Min),
        }
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.unwrapped_main(measurables, height),
            Axis::Vertical => self.wrapped_cross(measurables, height, IntrinsicSize::Max),
        }
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.wrapped_cross(measurables, width, IntrinsicSize::Min),
            Axis::Vertical => self.narrowest_main(measurables, width),
        }
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.wrapped_cross(measurables, width, IntrinsicSize::Max),
            Axis::Vertical => self.unwrapped_main(measurables, width),
        }
    }
}
