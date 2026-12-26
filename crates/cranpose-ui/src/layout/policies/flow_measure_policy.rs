use cranpose_ui_layout::{
    Axis, Constraints, IntrinsicSize, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

use super::pixel_grid::PixelGrid;
use crate::layout::core::{MeasurableRef, Measurables};

struct FlowLineCursor {
    main_spacing: f32,
    cross_spacing: f32,
    max_main: f32,
    cursor: f32,
    line_start: f32,
    line_cross: f32,
    longest_line: f32,
}

impl FlowLineCursor {
    #[inline]
    fn new(main_spacing: f32, cross_spacing: f32, max_main: f32) -> Self {
        Self {
            main_spacing,
            cross_spacing,
            max_main,
            cursor: 0.0,
            line_start: 0.0,
            line_cross: 0.0,
            longest_line: 0.0,
        }
    }

    #[inline]
    fn next_origin(&mut self, child_main: f32, child_cross: f32) -> (f32, f32) {
        if self.cursor > 0.0 && self.cursor + self.main_spacing + child_main > self.max_main {
            self.longest_line = self.longest_line.max(self.cursor);
            self.line_start += self.line_cross + self.cross_spacing;
            self.cursor = 0.0;
            self.line_cross = 0.0;
        }
        let main = if self.cursor > 0.0 {
            self.cursor + self.main_spacing
        } else {
            0.0
        };
        let line_start = self.line_start;
        self.cursor = main + child_main;
        self.line_cross = self.line_cross.max(child_cross);
        (main, line_start)
    }

    #[inline]
    fn total_extent(self) -> (f32, f32) {
        (
            self.longest_line.max(self.cursor),
            self.line_start + self.line_cross,
        )
    }
}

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

    fn resolve_size(
        &self,
        grid: PixelGrid,
        constraints: Constraints,
        flow: FlowLineCursor,
    ) -> (f32, cranpose_ui_layout::Measurement) {
        let (total_main, total_cross) = flow.total_extent();
        let (width_px, height_px) = self.along(total_main, total_cross);
        let width_px = width_px.clamp(
            grid.to_px(constraints.min_width),
            grid.to_px(constraints.max_width),
        );
        let height_px = height_px.clamp(
            grid.to_px(constraints.min_height),
            grid.to_px(constraints.max_height),
        );
        let size = crate::modifier::Size {
            width: grid.px_to_dp(width_px),
            height: grid.px_to_dp(height_px),
        };
        (width_px, size.into())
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

        let grid = PixelGrid::new(scope.density());
        let child_constraints = Constraints {
            min_width: 0.0,
            max_width: constraints.max_width,
            min_height: 0.0,
            max_height: constraints.max_height,
        };
        let (max_main, _) = self.along(
            grid.to_px(constraints.max_width),
            grid.to_px(constraints.max_height),
        );
        let mut flow = FlowLineCursor::new(
            grid.to_px(self.main_axis_spacing),
            grid.to_px(self.cross_axis_spacing),
            max_main,
        );
        let is_rtl = self.layout_direction.is_rtl();
        placements.reserve(num_children);
        for measurable in measurables {
            let placeable = measurable.measure(child_constraints);
            let width_px = grid.to_px(placeable.width());
            let height_px = grid.to_px(placeable.height());
            let (child_main, child_cross) = self.along(width_px, height_px);
            let (main, line_start) = flow.next_origin(child_main, child_cross);
            let (x_px, y_px) = self.along(main, line_start);
            // In RTL, store the right edge in pixels so the mirror loop below
            // needs no side buffer for child widths.
            let x = if is_rtl {
                x_px + width_px
            } else {
                grid.px_to_dp(x_px)
            };
            placements.push(Placement::new(
                placeable.node_id(),
                x,
                grid.px_to_dp(y_px),
                0.0,
            ));
        }

        let (container_width_px, measurement) = self.resolve_size(grid, constraints, flow);
        if is_rtl {
            for placement in placements.iter_mut() {
                let x_px = self
                    .layout_direction
                    .place_x(0.0, container_width_px, placement.x);
                placement.x = grid.px_to_dp(x_px);
            }
        }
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
