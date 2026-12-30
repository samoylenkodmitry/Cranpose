use cranpose_ui_graphics::{float::is_finite_positive, whole};
use cranpose_ui_layout::{
    Axis, Constraints, FlexParentData, MeasurePolicy, MeasureResult, MeasureScope, ParentData,
    Placement, bias_offset,
};

mod direct;
mod hold;
mod intrinsics;
mod weight_shares;

pub(in crate::layout) use direct::{DirectFlexMeasurement, DirectFlexParent};
use direct::{FlexSource, PlacementSink};
use intrinsics::ChildIntrinsic;
use weight_shares::WeightShares;

use super::{
    empty_measure_policy::empty_layout_hold,
    pixel_grid::PixelGrid,
    spare_flex_lists::{ChildCrossPlacement, FlexMeasuredChild, SpareFlexLists},
};
use crate::layout::{
    core::{Arrangement, HorizontalAlignment, LinearArrangement, Measurables, VerticalAlignment},
    modifier_chain_measure::Outcome,
};

/// Unified Flex layout policy that powers both Row and Column.
///
/// This policy implements Jetpack Compose's flex layout semantics:
/// - Measures children with proper loose constraints (min = 0 on both axes)
/// - Supports weighted distribution of remaining space
/// - Handles bounded/unbounded main axis correctly
/// - Implements correct intrinsics for both axes
///
/// ## Overflow Behavior
///
/// Like Jetpack Compose, this policy **allows children to overflow** their container bounds:
/// - Children can be positioned outside the parent's measured size
/// - Overflowing content is rendered (unless clipped by a modifier)
/// - When content overflows, distribution arrangements switch to `Start` to avoid negative spacing
/// - `SpacedBy` keeps its fixed inter-child spacing even when content overflows
///
/// Example: A Row with 300px of content in a 200px container will:
/// 1. Measure children at their natural sizes
/// 2. Detect overflow (300px > 200px)
/// 3. Switch to Start arrangement (pack children at the start)
/// 4. Position last children beyond the 200px boundary
///
/// To prevent overflow:
/// - Use weights for flexible sizing: `.weight(1.0, true)`
/// - Use `fillMaxWidth()`/`fillMaxHeight()` modifiers
/// - Design UI to fit within available space
/// - Add a clip modifier to hide overflowing content
///
/// ## Weighted Children
///
/// When the main axis is bounded and children have weights:
/// 1. Fixed children (no weight) are measured first
/// 2. Remaining space is distributed proportionally to weights
/// 3. Each weighted child gets: `remaining * (weight / total_weight)`
/// 4. If `fill=true`, child gets tight constraints; if `fill=false`, loose constraints
///
/// When the main axis is unbounded, weights are ignored (all children wrap content).
#[derive(Clone, Debug, PartialEq)]
pub struct FlexMeasurePolicy {
    /// Main axis direction (Horizontal for Row, Vertical for Column)
    pub axis: Axis,
    /// Arrangement along the main axis
    pub main_axis_arrangement: LinearArrangement,
    /// Alignment along the cross axis (used as default for children without explicit alignment)
    pub cross_axis_alignment: CrossAxisAlignment,
    /// The device pixel grid children are spaced and placed on, the
    /// composition's density.
    pub density: f32,
    /// Direction used to resolve horizontal order and start/end alignment.
    pub layout_direction: crate::LayoutDirection,
}

/// Cross-axis alignment for flex layouts.
/// This is axis-agnostic and gets interpreted based on the flex axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CrossAxisAlignment {
    /// Align to the start of the cross axis (Top for Row, Start for Column)
    Start,
    /// Align to the center of the cross axis
    Center,
    /// Align to the end of the cross axis (Bottom for Row, End for Column)
    End,
}

impl CrossAxisAlignment {
    /// Where a child sits in `available` space: see [`bias_offset`].
    fn align(&self, available: f32, child: f32, density: f32) -> f32 {
        let bias = match self {
            Self::Start => -1.0,
            Self::Center => 0.0,
            Self::End => 1.0,
        };
        bias_offset(bias, available, child, density)
    }
}

impl From<HorizontalAlignment> for CrossAxisAlignment {
    fn from(alignment: HorizontalAlignment) -> Self {
        match alignment {
            HorizontalAlignment::Start => Self::Start,
            HorizontalAlignment::CenterHorizontally => Self::Center,
            HorizontalAlignment::End => Self::End,
        }
    }
}

impl From<VerticalAlignment> for CrossAxisAlignment {
    fn from(alignment: VerticalAlignment) -> Self {
        match alignment {
            VerticalAlignment::Top => Self::Start,
            VerticalAlignment::CenterVertically => Self::Center,
            VerticalAlignment::Bottom => Self::End,
        }
    }
}

// Out of line: a row aligns few of its children by their baselines, and the
// read of one would keep the placement of the others from its loop.
#[cold]
#[inline(never)]
fn first_baseline(placeable: &cranpose_ui_layout::Placeable) -> Option<f32> {
    placeable.alignment_lines().first_baseline()
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "intrinsic measurement lives in intrinsics.rs"
)]
impl FlexMeasurePolicy {
    /// A flex layout along `axis` on the device pixel grid of `density`.
    pub fn new(
        axis: Axis,
        main_axis_arrangement: LinearArrangement,
        cross_axis_alignment: CrossAxisAlignment,
        density: f32,
    ) -> Self {
        crate::layout::modifier_chain_measure::register_direct_flex_measure(
            Self::measure_and_settle,
        );
        Self {
            axis,
            main_axis_arrangement,
            cross_axis_alignment,
            density,
            layout_direction: crate::LayoutDirection::Ltr,
        }
    }

    /// Creates a FlexMeasurePolicy for Row (horizontal main axis).
    pub fn row(
        horizontal_arrangement: LinearArrangement,
        vertical_alignment: VerticalAlignment,
        density: f32,
    ) -> Self {
        Self::new(
            Axis::Horizontal,
            horizontal_arrangement,
            vertical_alignment.into(),
            density,
        )
    }

    /// Creates a FlexMeasurePolicy for Column (vertical main axis).
    pub fn column(
        vertical_arrangement: LinearArrangement,
        horizontal_alignment: HorizontalAlignment,
        density: f32,
    ) -> Self {
        Self::new(
            Axis::Vertical,
            vertical_arrangement,
            horizontal_alignment.into(),
            density,
        )
    }

    pub(super) fn get_axis_constraints(&self, constraints: Constraints) -> (f32, f32, f32, f32) {
        match self.axis {
            Axis::Horizontal => (
                constraints.min_width,
                constraints.max_width,
                constraints.min_height,
                constraints.max_height,
            ),
            Axis::Vertical => (
                constraints.min_height,
                constraints.max_height,
                constraints.min_width,
                constraints.max_width,
            ),
        }
    }

    fn make_constraints(
        &self,
        min_main: f32,
        max_main: f32,
        min_cross: f32,
        max_cross: f32,
    ) -> Constraints {
        match self.axis {
            Axis::Horizontal => Constraints {
                min_width: min_main,
                max_width: max_main,
                min_height: min_cross,
                max_height: max_cross,
            },
            Axis::Vertical => Constraints {
                min_width: min_cross,
                max_width: max_cross,
                min_height: min_main,
                max_height: max_main,
            },
        }
    }

    pub(super) fn get_main_axis_size(&self, width: f32, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => width,
            Axis::Vertical => height,
        }
    }

    pub(super) fn get_cross_axis_size(&self, width: f32, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => height,
            Axis::Vertical => width,
        }
    }

    #[inline]
    fn default_cross_placement(&self) -> ChildCrossPlacement {
        match self.cross_axis_alignment {
            CrossAxisAlignment::Start => ChildCrossPlacement::Start,
            CrossAxisAlignment::Center => ChildCrossPlacement::Center,
            CrossAxisAlignment::End => ChildCrossPlacement::End,
        }
    }

    #[inline]
    fn child_cross_placement(&self, data: FlexParentData) -> ChildCrossPlacement {
        if self.axis == Axis::Horizontal && data.row_baseline {
            return ChildCrossPlacement::BaselineNone;
        }
        let align = match self.axis {
            Axis::Horizontal => data
                .row_alignment
                .map_or(self.cross_axis_alignment, Into::into),
            Axis::Vertical => data
                .column_alignment
                .map_or(self.cross_axis_alignment, Into::into),
        };
        match align {
            CrossAxisAlignment::Start => ChildCrossPlacement::Start,
            CrossAxisAlignment::Center => ChildCrossPlacement::Center,
            CrossAxisAlignment::End => ChildCrossPlacement::End,
        }
    }

    // Collects parent data, measures unweighted children, and tallies weights in
    // one pass. Each child is offered only the main-axis space the ones before
    // it leave, as `RowColumnMeasurementHelper` offers it, and spacing after a
    // child never runs past the main axis.
    fn measure_fixed_and_collect<S: FlexSource>(
        &self,
        measurables: S,
        children: &mut [FlexMeasuredChild],
        (max_main, max_cross): (f32, f32),
        spacing: f32,
    ) -> FixedPassSummary {
        let main_axis_bounded = max_main.is_finite();
        let default_cross = self.default_cross_placement();
        let mut summary = FixedPassSummary {
            fixed_space: 0.0,
            fixed_main: 0.0,
            max_cross_size: 0.0,
            before_baseline: 0.0,
            after_baseline: 0.0,
            child_cross_align: self.cross_axis_alignment != CrossAxisAlignment::Start,
            weighted_count: 0,
            total_weight: 0.0,
        };
        for (index, slot) in children.iter_mut().enumerate() {
            let (mut cross_placement, row_baseline) =
                if let Some(data) = measurables.flex_parent_data_if_present(index) {
                    let placement = self.child_cross_placement(data);
                    summary.child_cross_align |= !matches!(placement, ChildCrossPlacement::Start);
                    if data.has_weight() {
                        summary.weighted_count += 1;
                        summary.total_weight += data.weight;
                        *slot = FlexMeasuredChild::weighted(data, placement);
                        continue;
                    }
                    (
                        placement,
                        self.axis == Axis::Horizontal && data.row_baseline,
                    )
                } else {
                    (default_cross, false)
                };
            let available_main = if main_axis_bounded {
                (max_main - summary.fixed_space).max(0.0)
            } else {
                max_main
            };
            let child_constraints = self.make_constraints(0.0, available_main, 0.0, max_cross);
            let (node_id, width, height) = if row_baseline {
                let placeable = measurables.measure(index, child_constraints);
                let (width, height) = (placeable.width(), placeable.height());
                cross_placement = read_child_baseline(
                    &placeable,
                    height,
                    &mut summary.before_baseline,
                    &mut summary.after_baseline,
                );
                (placeable.node_id(), width, height)
            } else {
                let (node_id, size) = measurables.measure_size(index, child_constraints);
                (node_id, size.width, size.height)
            };
            let main_size = self.get_main_axis_size(width, height);
            let cross_size = self.get_cross_axis_size(width, height);
            let spacing_after = if main_axis_bounded {
                spacing.min(available_main - main_size).max(0.0)
            } else {
                spacing
            };
            summary.fixed_space += main_size + spacing_after;
            summary.fixed_main += main_size;
            summary.max_cross_size = summary.max_cross_size.max(cross_size);
            if !cross_size.is_finite() {
                summary.child_cross_align = true;
            }
            *slot = FlexMeasuredChild::measured(node_id, main_size, cross_size, cross_placement);
        }
        summary
    }

    pub(super) fn spacing(&self) -> f32 {
        self.main_axis_arrangement.spacing(self.density)
    }

    #[inline(never)]
    fn measure_weighted_children<S: FlexSource>(
        &self,
        measurables: S,
        children: &mut [FlexMeasuredChild],
        (max_main, max_cross): (f32, f32),
        spacing: f32,
        summary: &mut FixedPassSummary,
    ) -> f32 {
        let mut shares = max_main.is_finite().then(|| {
            let remaining_main =
                (max_main - summary.fixed_space - spacing * (summary.weighted_count - 1) as f32)
                    .max(0.0);
            WeightShares::from_children(
                remaining_main,
                summary.total_weight,
                children,
                self.density,
            )
        });
        let mut weighted_main = 0.0_f32;
        for (index, child) in children.iter_mut().enumerate() {
            let Some(weight) = child.weight else {
                continue;
            };
            let constraints = if let Some(shares) = &mut shares {
                let allocated = shares.next_share(weight.value);
                let minimum = if weight.fill { allocated } else { 0.0 };
                self.make_constraints(minimum, allocated, 0.0, max_cross)
            } else {
                self.make_constraints(0.0, max_main, 0.0, max_cross)
            };
            let placeable = measurables.measure(index, constraints);
            let (width, height) = (placeable.width(), placeable.height());
            let main_size = self.get_main_axis_size(width, height);
            let cross_size = self.get_cross_axis_size(width, height);
            weighted_main += main_size;
            summary.max_cross_size = summary.max_cross_size.max(cross_size);
            if !cross_size.is_finite() {
                summary.child_cross_align = true;
            }
            let cross_placement = if self.axis == Axis::Horizontal
                && matches!(child.cross_placement, ChildCrossPlacement::BaselineNone)
            {
                read_child_baseline(
                    &placeable,
                    height,
                    &mut summary.before_baseline,
                    &mut summary.after_baseline,
                )
            } else {
                child.cross_placement
            };
            *child = FlexMeasuredChild::measured(
                placeable.node_id(),
                main_size,
                cross_size,
                cross_placement,
            );
        }
        weighted_main
    }

    #[inline]
    fn push_child_placement<T: PlacementSink>(
        &self,
        (index, child): (usize, &FlexMeasuredChild),
        main_pos: f32,
        (container_cross, before_baseline, container_width): (f32, f32, f32),
        sink: &mut T,
    ) {
        let cross_pos = self.cross_axis_position(child, container_cross, before_baseline);
        let (x, y, child_width) = match self.axis {
            Axis::Horizontal => (main_pos, cross_pos, child.main),
            Axis::Vertical => (cross_pos, main_pos, child.cross),
        };
        let x = self
            .layout_direction
            .place_x(x, container_width, child_width);
        sink.place(index, child.node_id, x, y);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn push_simple_placement<T: PlacementSink>(
        &self,
        (index, child): (usize, &FlexMeasuredChild),
        main_pos: f32,
        cross_origin: CrossOrigin,
        sink: &mut T,
    ) {
        match cross_origin {
            CrossOrigin::Direct => {
                let (x, y) = match self.axis {
                    Axis::Horizontal => (main_pos, 0.0),
                    Axis::Vertical => (0.0, main_pos),
                };
                sink.place(index, child.node_id, x, y);
            }
            CrossOrigin::Aligned(cross_bounds) => {
                self.push_child_placement((index, child), main_pos, cross_bounds, sink);
            }
        }
    }

    fn try_place_simple<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        (container_main, container_cross, before_baseline): (f32, f32, f32),
        children: &[FlexMeasuredChild],
        child_cross_align: CrossPlacementHint,
        sink: &mut T,
    ) -> bool {
        let grid = PixelGrid::new(self.density);
        if !grid.is_snapped() {
            return false;
        }
        let container_width = match self.axis {
            Axis::Horizontal => container_main,
            Axis::Vertical => container_cross,
        };
        let cross_origin = if !self.layout_direction.is_rtl()
            && matches!(child_cross_align, CrossPlacementHint::AllStart)
            && container_cross.is_finite()
        {
            CrossOrigin::Direct
        } else {
            CrossOrigin::Aligned((container_cross, before_baseline, container_width))
        };
        let last = children.len().saturating_sub(1);

        match arrangement {
            LinearArrangement::Start => {
                sink.reserve(children.len());
                let mut cursor_px = 0.0_f32;
                for (index, child) in children.iter().enumerate() {
                    let pos_px = if cursor_px < 8_388_608.0 {
                        cursor_px
                    } else {
                        whole::floor(cursor_px + 0.5)
                    };
                    if index < last {
                        cursor_px += grid.to_px(child.main);
                    }
                    self.push_simple_placement(
                        (index, child),
                        grid.px_to_dp(pos_px),
                        cross_origin,
                        sink,
                    );
                }
                true
            }
            LinearArrangement::SpacedBy(spacing_dp) => {
                sink.reserve(children.len());
                let total_px = grid.to_px(container_main);
                let spacing_px = grid.to_px(spacing_dp.max(0.0));
                let mut occupied_px = 0.0_f32;
                for (index, child) in children.iter().enumerate() {
                    let size_px = grid.to_px(child.main);
                    let pos_px = occupied_px.min(total_px - size_px);
                    if index < last {
                        let end_px = pos_px + size_px;
                        occupied_px = end_px + spacing_px.min(total_px - end_px);
                    }
                    self.push_simple_placement(
                        (index, child),
                        grid.px_to_dp(pos_px),
                        cross_origin,
                        sink,
                    );
                }
                true
            }
            _ => false,
        }
    }

    fn place_arranged<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        (container_main, container_cross, before_baseline, container_width): (f32, f32, f32, f32),
        children: &[FlexMeasuredChild],
        (main_sizes, main_positions): (&mut [f32], &mut [f32]),
        sink: &mut T,
    ) {
        for (dst, child) in main_sizes.iter_mut().zip(children) {
            *dst = child.main;
        }
        arrangement.arrange(self.density, container_main, main_sizes, main_positions);
        sink.reserve(children.len());
        for (index, (child, &main_pos)) in children.iter().zip(main_positions.iter()).enumerate() {
            self.push_child_placement(
                (index, child),
                main_pos,
                (container_cross, before_baseline, container_width),
                sink,
            );
        }
    }

    #[inline(never)]
    fn place_arranged_small<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        container_bounds: (f32, f32, f32, f32),
        children: &[FlexMeasuredChild],
        sink: &mut T,
    ) {
        let mut main_sizes = [0.0_f32; SMALL_FLEX_CHILDREN];
        let mut main_positions = [0.0_f32; SMALL_FLEX_CHILDREN];
        let count = children.len();
        self.place_arranged(
            arrangement,
            container_bounds,
            children,
            (&mut main_sizes[..count], &mut main_positions[..count]),
            sink,
        );
    }

    fn measure_children_core<S: FlexSource, T: PlacementSink>(
        &self,
        measurables: S,
        constraints: Constraints,
        children: &mut [FlexMeasuredChild],
        main_scratch: Option<(&mut Vec<f32>, &mut Vec<f32>)>,
        (sink, hold): (&mut T, Option<&mut crate::widgets::nodes::MeasuredHold>),
    ) -> (cranpose_ui_layout::Measurement, Outcome) {
        let bounds = self.get_axis_constraints(constraints);
        let spacing = self.spacing();
        let mut summary =
            self.measure_fixed_and_collect(measurables, children, (bounds.1, bounds.3), spacing);
        let num_children = children.len();
        let total_spacing = if num_children > 1 {
            spacing * (num_children - 1) as f32
        } else {
            0.0
        };
        let weighted_main = if summary.weighted_count > 0 {
            self.measure_weighted_children(
                measurables,
                children,
                (bounds.1, bounds.3),
                spacing,
                &mut summary,
            )
        } else {
            0.0
        };
        let total_main = summary.fixed_main + weighted_main + total_spacing;
        let (arrangement, container, size) = self.resolve_container(
            bounds,
            (
                total_main,
                summary.max_cross_size,
                summary.before_baseline,
                summary.after_baseline,
            ),
        );
        if sink.is_discarded() {
            return (size.into(), Outcome::Discarded);
        }
        // Compute the hold before `sink` settles children, because settling
        // clears `measured_this_pass` on direct child records.
        if let Some(out_hold) = hold {
            let actual = crate::modifier::Size {
                width: container.0,
                height: container.1,
            };
            let natural = crate::modifier::Size {
                width: total_main,
                height: summary.max_cross_size,
            };
            *out_hold = if summary.weighted_count == 0 && actual == natural {
                self.measure_hold_for_unweighted(measurables, children, bounds.1, spacing, size)
            } else {
                debug_assert!(
                    self.measure_hold_for(measurables, constraints, size)
                        .is_none(),
                    "FlexMeasurePolicy skipped a non-None measure_hold"
                );
                crate::widgets::nodes::MeasuredHold::None
            };
        }
        let cross_hint = if summary.child_cross_align {
            CrossPlacementHint::Aligned
        } else {
            CrossPlacementHint::AllStart
        };
        if !self.try_place_simple(arrangement, container, children, cross_hint, sink) {
            let placement_bounds = (container.0, container.1, container.2, size.width);
            match main_scratch {
                Some((main_sizes, main_positions)) => {
                    main_sizes.resize(num_children, 0.0);
                    main_positions.resize(num_children, 0.0);
                    self.place_arranged(
                        arrangement,
                        placement_bounds,
                        children,
                        (main_sizes, main_positions),
                        sink,
                    );
                }
                None => {
                    self.place_arranged_small(arrangement, placement_bounds, children, sink);
                }
            }
        }
        sink.finish();
        (size.into(), Outcome::Stands)
    }

    fn measure_flex_core<S: FlexSource, T: PlacementSink>(
        &self,
        measurables: S,
        constraints: Constraints,
        sink: &mut T,
        hold: Option<&mut crate::widgets::nodes::MeasuredHold>,
    ) -> (cranpose_ui_layout::Measurement, Outcome) {
        sink.clear();
        let num_children = measurables.len();
        if num_children == 0 {
            let (width, height) = constraints.constrain(0.0, 0.0);
            let size = crate::modifier::Size { width, height };
            if let Some(out_hold) = hold {
                *out_hold = crate::widgets::nodes::MeasuredHold::from_option(empty_layout_hold(
                    constraints,
                    size,
                ));
            }
            sink.finish();
            return (size.into(), Outcome::Stands);
        }
        if num_children <= 2 {
            let mut stack = [FlexMeasuredChild::ZERO; 2];
            return self.measure_children_core(
                measurables,
                constraints,
                &mut stack[..num_children],
                None,
                (sink, hold),
            );
        }
        if num_children <= SMALL_FLEX_CHILDREN {
            let mut stack = [FlexMeasuredChild::ZERO; SMALL_FLEX_CHILDREN];
            return self.measure_children_core(
                measurables,
                constraints,
                &mut stack[..num_children],
                None,
                (sink, hold),
            );
        }

        let mut lists = SpareFlexLists::take();
        lists.children.resize(num_children, FlexMeasuredChild::ZERO);
        let result = self.measure_children_core(
            measurables,
            constraints,
            &mut lists.children,
            Some((&mut lists.main_sizes, &mut lists.main_positions)),
            (sink, hold),
        );
        SpareFlexLists::give(lists);
        result
    }

    fn measure_flex_into(
        &self,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
        hold: Option<&mut Option<cranpose_ui_layout::ConstraintsHold>>,
    ) -> cranpose_ui_layout::Measurement {
        let mut measured_hold = crate::widgets::nodes::MeasuredHold::None;
        let hold_slot = hold.is_some().then_some(&mut measured_hold);
        let measurement = self
            .measure_flex_core(measurables, constraints, placements, hold_slot)
            .0;
        if let Some(out_hold) = hold {
            *out_hold = measured_hold.to_constraints_hold(constraints, measurement.size);
        }
        measurement
    }

    fn resolve_container(
        &self,
        (min_main, max_main, min_cross, max_cross): (f32, f32, f32, f32),
        (total_main, max_cross_size, before_baseline, after_baseline): (f32, f32, f32, f32),
    ) -> (LinearArrangement, (f32, f32, f32), crate::modifier::Size) {
        let container_main = total_main.clamp(min_main, max_main);
        let container_cross = max_cross_size
            .max(before_baseline + after_baseline)
            .clamp(min_cross, max_cross);
        let arrangement = if total_main > container_main && !self.main_axis_arrangement.is_spaced()
        {
            LinearArrangement::Start
        } else {
            self.main_axis_arrangement
        };
        let (width, height) = match self.axis {
            Axis::Horizontal => (container_main, container_cross),
            Axis::Vertical => (container_cross, container_main),
        };
        (
            arrangement,
            (container_main, container_cross, before_baseline),
            crate::modifier::Size { width, height },
        )
    }

    #[inline]
    fn cross_axis_position(
        &self,
        child: &FlexMeasuredChild,
        container_cross: f32,
        before_baseline: f32,
    ) -> f32 {
        let alignment = match child.cross_placement {
            ChildCrossPlacement::Baseline(baseline) => return before_baseline - baseline,
            ChildCrossPlacement::BaselineNone => return 0.0,
            ChildCrossPlacement::Start => CrossAxisAlignment::Start,
            ChildCrossPlacement::Center => CrossAxisAlignment::Center,
            ChildCrossPlacement::End => CrossAxisAlignment::End,
        };
        if (alignment == CrossAxisAlignment::Start
            || child.cross.to_bits() == container_cross.to_bits())
            && container_cross.is_finite()
            && child.cross.is_finite()
            && is_finite_positive(self.density)
        {
            return 0.0;
        }
        alignment.align(container_cross, child.cross, self.density)
    }
}

const SMALL_FLEX_CHILDREN: usize = 4;

#[derive(Clone, Copy)]
enum CrossOrigin {
    Direct,
    Aligned((f32, f32, f32)),
}

#[derive(Clone, Copy)]
enum CrossPlacementHint {
    AllStart,
    Aligned,
}

struct FixedPassSummary {
    fixed_space: f32,
    fixed_main: f32,
    max_cross_size: f32,
    before_baseline: f32,
    after_baseline: f32,
    child_cross_align: bool,
    weighted_count: usize,
    total_weight: f32,
}

fn read_child_baseline(
    placeable: &cranpose_ui_layout::Placeable,
    height: f32,
    before_baseline: &mut f32,
    after_baseline: &mut f32,
) -> ChildCrossPlacement {
    match first_baseline(placeable) {
        Some(baseline) => {
            *before_baseline = before_baseline.max(baseline);
            *after_baseline = after_baseline.max(height - baseline);
            ChildCrossPlacement::Baseline(baseline)
        }
        None => ChildCrossPlacement::BaselineNone,
    }
}

impl MeasurePolicy for FlexMeasurePolicy {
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

    /// A child's weight, or where it sits across the row or column.
    fn reads_parent_data_change(&self, before: &ParentData, after: &ParentData) -> bool {
        FlexParentData::from(before) != FlexParentData::from(after)
    }

    /// A row or column of unweighted children holds while each child holds
    /// under the main-axis space the ones before it leave, the spacing
    /// after each keeps its full width, and the bounds still fit the sum.
    fn measure_hold(
        &self,
        measurables: Measurables<'_>,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        self.measure_hold_for(measurables, constraints, size)
    }

    fn measure_into(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        self.measure_flex_into(measurables, constraints, placements, None)
    }

    fn measure_into_with_hold(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
        hold: &mut Option<cranpose_ui_layout::ConstraintsHold>,
    ) -> cranpose_ui_layout::Measurement {
        self.measure_flex_into(measurables, constraints, placements, Some(hold))
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        self.intrinsic_range(
            measurables,
            cranpose_ui_layout::IntrinsicKind::MinWidth(height),
        )
        .size
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        self.intrinsic_range(
            measurables,
            cranpose_ui_layout::IntrinsicKind::MaxWidth(height),
        )
        .size
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        self.intrinsic_range(
            measurables,
            cranpose_ui_layout::IntrinsicKind::MinHeight(width),
        )
        .size
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        self.intrinsic_range(
            measurables,
            cranpose_ui_layout::IntrinsicKind::MaxHeight(width),
        )
        .size
    }

    fn intrinsic_range(
        &self,
        measurables: Measurables<'_>,
        kind: cranpose_ui_layout::IntrinsicKind,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        use cranpose_ui_layout::IntrinsicKind;
        match (self.axis, kind) {
            (Axis::Horizontal, IntrinsicKind::MinWidth(height)) => {
                self.intrinsic_main_size(measurables, height, ChildIntrinsic::MinWidth)
            }
            (Axis::Horizontal, IntrinsicKind::MaxWidth(height)) => {
                self.intrinsic_main_size(measurables, height, ChildIntrinsic::MaxWidth)
            }
            (Axis::Horizontal, IntrinsicKind::MinHeight(width)) => self.intrinsic_cross_size(
                measurables,
                width,
                ChildIntrinsic::MaxWidth,
                ChildIntrinsic::MinHeight,
            ),
            (Axis::Horizontal, IntrinsicKind::MaxHeight(width)) => self.intrinsic_cross_size(
                measurables,
                width,
                ChildIntrinsic::MaxWidth,
                ChildIntrinsic::MaxHeight,
            ),
            (Axis::Vertical, IntrinsicKind::MinWidth(height)) => self.intrinsic_cross_size(
                measurables,
                height,
                ChildIntrinsic::MaxHeight,
                ChildIntrinsic::MinWidth,
            ),
            (Axis::Vertical, IntrinsicKind::MaxWidth(height)) => self.intrinsic_cross_size(
                measurables,
                height,
                ChildIntrinsic::MaxHeight,
                ChildIntrinsic::MaxWidth,
            ),
            (Axis::Vertical, IntrinsicKind::MinHeight(width)) => {
                self.intrinsic_main_size(measurables, width, ChildIntrinsic::MinHeight)
            }
            (Axis::Vertical, IntrinsicKind::MaxHeight(width)) => {
                self.intrinsic_main_size(measurables, width, ChildIntrinsic::MaxHeight)
            }
        }
    }
}
