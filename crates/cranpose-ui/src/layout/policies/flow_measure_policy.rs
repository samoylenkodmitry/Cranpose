use cranpose_ui_graphics::whole;
use cranpose_ui_layout::{
    Axis, Constraints, IntrinsicSize, MeasurePolicy, MeasureResult, MeasureScope, Placement,
};

use super::spare_flex_lists::SpareFlow;
use crate::layout::core::{MeasurableRef, Measurables};

const SMALL_FLOW_CHILDREN: usize = 4;

#[derive(Clone, Copy)]
enum FlowGrid {
    Unsnapped,
    Unit,
    Scaled(f32),
}

impl FlowGrid {
    #[inline]
    fn new(density: f32) -> Self {
        if !(density > 0.0 && density.is_finite()) {
            Self::Unsnapped
        } else if density.to_bits() == 1.0_f32.to_bits() {
            Self::Unit
        } else {
            Self::Scaled(density)
        }
    }

    #[inline]
    fn to_px(self, value: f32) -> f32 {
        match self {
            Self::Unsnapped => value,
            Self::Unit => whole::floor(value + 0.5),
            Self::Scaled(density) => whole::floor(value * density + 0.5),
        }
    }

    #[inline]
    fn px_to_dp(self, pixels: f32) -> f32 {
        match self {
            Self::Unsnapped | Self::Unit => pixels,
            Self::Scaled(density) => pixels / density,
        }
    }
}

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

    fn flow_setup(
        &self,
        density: f32,
        constraints: Constraints,
    ) -> (FlowGrid, Constraints, FlowLineCursor) {
        let grid = FlowGrid::new(density);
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
        let flow = FlowLineCursor::new(
            grid.to_px(self.main_axis_spacing),
            grid.to_px(self.cross_axis_spacing),
            max_main,
        );
        (grid, child_constraints, flow)
    }

    fn resolve_size(
        &self,
        grid: FlowGrid,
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

    // LTR places each child directly into `placements` in one pass with no intermediate buffer.
    fn measure_ltr_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        let (grid, child_constraints, mut flow) = self.flow_setup(scope.density(), constraints);
        placements.reserve(measurables.len());
        for measurable in measurables {
            let placeable = measurable.measure(child_constraints);
            let width_px = grid.to_px(placeable.width());
            let height_px = grid.to_px(placeable.height());
            let (child_main, child_cross) = self.along(width_px, height_px);
            let (main, line_start) = flow.next_origin(child_main, child_cross);
            let (x_px, y_px) = self.along(main, line_start);
            placements.push(Placement::new(
                placeable.node_id(),
                grid.px_to_dp(x_px),
                grid.px_to_dp(y_px),
                0.0,
            ));
        }
        self.resolve_size(grid, constraints, flow).1
    }

    #[inline(never)]
    fn measure_rtl_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        widths_px: &mut [f32],
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        let (grid, child_constraints, mut flow) = self.flow_setup(scope.density(), constraints);
        placements.reserve(measurables.len());
        for (dst_width, measurable) in widths_px.iter_mut().zip(measurables) {
            let placeable = measurable.measure(child_constraints);
            let width_px = grid.to_px(placeable.width());
            let height_px = grid.to_px(placeable.height());
            *dst_width = width_px;
            let (child_main, child_cross) = self.along(width_px, height_px);
            let (main, line_start) = flow.next_origin(child_main, child_cross);
            let (x_px, y_px) = self.along(main, line_start);
            placements.push(Placement::new(
                placeable.node_id(),
                x_px,
                grid.px_to_dp(y_px),
                0.0,
            ));
        }
        let (container_width_px, measurement) = self.resolve_size(grid, constraints, flow);
        for (placement, &child_width_px) in placements.iter_mut().zip(widths_px.iter()) {
            let x_px =
                self.layout_direction
                    .place_x(placement.x, container_width_px, child_width_px);
            placement.x = grid.px_to_dp(x_px);
        }
        measurement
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
        if !self.layout_direction.is_rtl() {
            return self.measure_ltr_into(scope, measurables, constraints, placements);
        }
        if num_children <= SMALL_FLOW_CHILDREN {
            let mut stack = [0.0_f32; SMALL_FLOW_CHILDREN];
            return self.measure_rtl_into(
                scope,
                measurables,
                constraints,
                &mut stack[..num_children],
                placements,
            );
        }

        let mut widths_px = SpareFlow::take();
        widths_px.resize(num_children, 0.0);
        let measurement =
            self.measure_rtl_into(scope, measurables, constraints, &mut widths_px, placements);
        SpareFlow::give(widths_px);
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
