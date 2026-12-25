use cranpose_ui_graphics::whole;
use cranpose_ui_layout::{
    Axis, Constraints, FlexParentData, MeasurePolicy, MeasureResult, MeasureScope, ParentData,
    Placement, bias_offset, round_to_px,
};

use super::{
    empty_measure_policy::empty_layout_hold,
    spare_flex_lists::{FlexChild, FlexLists, SpareFlexLists},
};
use crate::layout::core::{
    Arrangement, HorizontalAlignment, LinearArrangement, MeasurableRef, Measurables,
    VerticalAlignment,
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
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// Compose's weight distribution in whole device pixels: each weighted
/// child's share of the remaining space rounded half up, and the pixels
/// that rounding gained or lost handed back one per child from the first.
pub(crate) struct WeightShares {
    density: f32,
    unit_px: f32,
    remainder_px: f32,
}

impl WeightShares {
    pub(crate) fn new(
        remaining: f32,
        weights: impl Iterator<Item = f32> + Clone,
        density: f32,
    ) -> Self {
        let density = if density > 0.0 && density.is_finite() {
            density
        } else {
            1.0
        };
        let total_weight: f32 = weights.clone().sum();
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

    /// The main-axis size of the next weighted child, which weighs `weight`.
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

impl FlexMeasurePolicy {
    /// A flex layout along `axis` on the device pixel grid of `density`.
    pub fn new(
        axis: Axis,
        main_axis_arrangement: LinearArrangement,
        cross_axis_alignment: CrossAxisAlignment,
        density: f32,
    ) -> Self {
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

    fn get_axis_constraints(&self, constraints: Constraints) -> (f32, f32, f32, f32) {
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

    fn get_main_axis_size(&self, width: f32, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => width,
            Axis::Vertical => height,
        }
    }

    fn get_cross_axis_size(&self, width: f32, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => height,
            Axis::Vertical => width,
        }
    }

    /// Measures the unweighted children in order and returns Compose's
    /// `fixedSpace` with the largest cross size. Each child is offered only
    /// the main-axis space the ones before it leave, as
    /// `RowColumnMeasurementHelper` offers it, and the spacing after a child
    /// never runs past the main axis.
    fn measure_fixed_children(
        &self,
        measurables: Measurables<'_>,
        children: &mut [FlexChild],
        (max_main, max_cross): (f32, f32),
        spacing: f32,
    ) -> (f32, f32, f32, bool) {
        let main_axis_bounded = max_main.is_finite();
        let mut fixed_space = 0.0_f32;
        let mut total_main = 0.0_f32;
        let mut max_cross_size = 0.0_f32;
        let mut has_baseline = false;
        let check_baseline = self.axis == Axis::Horizontal;
        for (child, measurable) in children.iter_mut().zip(measurables) {
            if child.data.has_weight() {
                continue;
            }
            if check_baseline && child.data.row_baseline {
                has_baseline = true;
            }
            let available_main = if main_axis_bounded {
                (max_main - fixed_space).max(0.0)
            } else {
                max_main
            };
            let placeable =
                measurable.measure(self.make_constraints(0.0, available_main, 0.0, max_cross));
            let main_size = self.get_main_axis_size(placeable.width(), placeable.height());
            let spacing_after = if main_axis_bounded {
                spacing.min(available_main - main_size).max(0.0)
            } else {
                spacing
            };
            fixed_space += main_size + spacing_after;
            total_main += main_size;
            max_cross_size =
                max_cross_size.max(self.get_cross_axis_size(placeable.width(), placeable.height()));
            child.placeable = Some(placeable);
        }
        (fixed_space, total_main, max_cross_size, has_baseline)
    }

    // Compose's intrinsic size along the main axis: the sizes `main_axis`
    // gives of the unweighted children, the space in which each weighted
    // child gets its own size, and the spacing.
    #[inline(never)]
    fn intrinsic_main_size(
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
            + self.get_spacing() * (measurables.len() - 1) as f32
    }

    // Compose's intrinsic size across the main axis, in `main_available`
    // main-axis space: each unweighted child asks for the main-axis size
    // `main_axis` gives it, up to what the children before it leave, and
    // the weighted children share the rest. `cross_axis` gives a child's
    // cross size in the main-axis space it gets.
    #[inline(never)]
    fn intrinsic_cross_size(
        &self,
        measurables: Measurables<'_>,
        main_available: f32,
        main_axis: ChildIntrinsic,
        cross_axis: ChildIntrinsic,
    ) -> f32 {
        if measurables.is_empty() {
            return 0.0;
        }
        let mut fixed_space =
            (self.get_spacing() * (measurables.len() - 1) as f32).min(main_available);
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

    fn get_spacing(&self) -> f32 {
        self.main_axis_arrangement.spacing(self.density)
    }

    fn measure_weighted_children(
        &self,
        measurables: Measurables<'_>,
        children: &mut [FlexChild],
        (max_main, max_cross): (f32, f32),
        (fixed_space, spacing): (f32, f32),
    ) -> f32 {
        let weights = children
            .iter()
            .filter(|child| child.data.has_weight())
            .map(|child| child.data.weight);
        let weighted = weights.clone().count();
        if weighted == 0 {
            return 0.0;
        }
        let remaining_main = (max_main - fixed_space - spacing * (weighted - 1) as f32).max(0.0);
        let mut shares = WeightShares::new(remaining_main, weights, self.density);
        let mut max_cross_size = 0.0_f32;
        for (child, measurable) in children.iter_mut().zip(measurables) {
            let data = child.data;
            if !data.has_weight() {
                continue;
            }
            let constraints = if max_main.is_finite() {
                let allocated = shares.next_share(data.weight);
                let minimum = if data.fill { allocated } else { 0.0 };
                self.make_constraints(minimum, allocated, 0.0, max_cross)
            } else {
                self.make_constraints(0.0, max_main, 0.0, max_cross)
            };
            let placeable = measurable.measure(constraints);
            max_cross_size =
                max_cross_size.max(self.get_cross_axis_size(placeable.width(), placeable.height()));
            child.placeable = Some(placeable);
        }
        max_cross_size
    }

    fn measured_extents(&self, children: &[FlexChild]) -> (f32, f32, f32) {
        let mut main = 0.0;
        let mut before = 0.0_f32;
        let mut after = 0.0_f32;
        for (placeable, data) in measured(children) {
            main += self.get_main_axis_size(placeable.width(), placeable.height());
            if self.axis == Axis::Horizontal
                && data.row_baseline
                && let Some(baseline) = first_baseline(placeable)
            {
                before = before.max(baseline);
                after = after.max(placeable.height() - baseline);
            }
        }
        (main, before, after)
    }

    #[inline]
    fn push_placement(
        &self,
        placeable: &cranpose_ui_layout::Placeable,
        data: FlexParentData,
        (main_pos, container_cross, before_baseline, container_width): (f32, f32, f32, f32),
        placements: &mut Vec<Placement>,
    ) {
        let cross_pos = self.cross_axis_position(placeable, data, container_cross, before_baseline);
        let (x, y) = match self.axis {
            Axis::Horizontal => (main_pos, cross_pos),
            Axis::Vertical => (cross_pos, main_pos),
        };
        let x = self
            .layout_direction
            .place_x(x, container_width, placeable.width());
        placements.push(Placement::new(placeable.node_id(), x, y, 0.0));
    }

    fn try_place_simple(
        &self,
        arrangement: LinearArrangement,
        (container_main, container_cross, before_baseline): (f32, f32, f32),
        children: &[FlexChild],
        placements: &mut Vec<Placement>,
    ) -> bool {
        let density = self.density;
        if !(density > 0.0 && density.is_finite()) {
            return false;
        }
        let container_width = match self.axis {
            Axis::Horizontal => container_main,
            Axis::Vertical => container_cross,
        };
        let unit_density = density.to_bits() == 1.0_f32.to_bits();
        let to_px = |v: f32| {
            if unit_density {
                whole::floor(v + 0.5)
            } else {
                whole::floor(v * density + 0.5)
            }
        };
        let from_px = |px: f32| if unit_density { px } else { px / density };

        match arrangement {
            LinearArrangement::Start => {
                placements.reserve(children.len());
                let mut cursor_px = 0.0_f32;
                for (placeable, data) in measured(children) {
                    let pos_px = if cursor_px < 8_388_608.0 {
                        cursor_px
                    } else {
                        whole::floor(cursor_px + 0.5)
                    };
                    let main_pos = from_px(pos_px);
                    cursor_px +=
                        to_px(self.get_main_axis_size(placeable.width(), placeable.height()));
                    self.push_placement(
                        placeable,
                        data,
                        (main_pos, container_cross, before_baseline, container_width),
                        placements,
                    );
                }
                true
            }
            LinearArrangement::SpacedBy(spacing_dp) => {
                placements.reserve(children.len());
                let total_px = to_px(container_main);
                let spacing_px = to_px(spacing_dp.max(0.0));
                let mut occupied_px = 0.0_f32;
                for (placeable, data) in measured(children) {
                    let size_px =
                        to_px(self.get_main_axis_size(placeable.width(), placeable.height()));
                    let pos_px = occupied_px.min(total_px - size_px);
                    let end_px = pos_px + size_px;
                    occupied_px = end_px + spacing_px.min(total_px - end_px);
                    self.push_placement(
                        placeable,
                        data,
                        (
                            from_px(pos_px),
                            container_cross,
                            before_baseline,
                            container_width,
                        ),
                        placements,
                    );
                }
                true
            }
            _ => false,
        }
    }

    fn place_children(
        &self,
        arrangement: LinearArrangement,
        (container_main, container_cross, before_baseline): (f32, f32, f32),
        lists: &mut FlexLists,
        placements: &mut Vec<Placement>,
    ) {
        if self.try_place_simple(
            arrangement,
            (container_main, container_cross, before_baseline),
            &lists.children,
            placements,
        ) {
            return;
        }
        let FlexLists {
            children,
            main_sizes,
            main_positions,
        } = lists;
        let container_width = match self.axis {
            Axis::Horizontal => container_main,
            Axis::Vertical => container_cross,
        };
        let density = self.density;
        placements.reserve(children.len());
        main_sizes.extend(
            measured(children).map(|(p, _)| self.get_main_axis_size(p.width(), p.height())),
        );
        main_positions.resize(main_sizes.len(), 0.0);
        arrangement.arrange(density, container_main, main_sizes, main_positions);
        for ((placeable, data), &main_pos) in measured(children).zip(main_positions.iter()) {
            self.push_placement(
                placeable,
                data,
                (main_pos, container_cross, before_baseline, container_width),
                placements,
            );
        }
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

    fn try_measure_small_unweighted(
        &self,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> Option<cranpose_ui_layout::Measurement> {
        const SMALL_LIMIT: usize = 4;
        let num_children = measurables.len();
        if num_children > SMALL_LIMIT {
            return None;
        }
        let mut stack: [FlexChild; SMALL_LIMIT] = std::array::from_fn(|_| FlexChild::default());
        for (slot, child) in stack.iter_mut().zip(measurables) {
            let data = child.flex_parent_data();
            if data.has_weight() {
                return None;
            }
            slot.data = data;
        }
        let bounds = self.get_axis_constraints(constraints);
        let spacing = self.get_spacing();
        let children = &mut stack[..num_children];
        let (_, fixed_main, max_cross_size, has_baseline) =
            self.measure_fixed_children(measurables, children, (bounds.1, bounds.3), spacing);
        let total_spacing = spacing * num_children.saturating_sub(1) as f32;
        let (measured_main, before_baseline, after_baseline) = if has_baseline {
            self.measured_extents(children)
        } else {
            (fixed_main, 0.0, 0.0)
        };
        let (arrangement, container, size) = self.resolve_container(
            bounds,
            (
                measured_main + total_spacing,
                max_cross_size,
                before_baseline,
                after_baseline,
            ),
        );
        if !self.try_place_simple(arrangement, container, children, placements) {
            let mut main_sizes = [0.0_f32; SMALL_LIMIT];
            let mut main_positions = [0.0_f32; SMALL_LIMIT];
            let mut count = 0usize;
            for (placeable, _) in measured(children) {
                main_sizes[count] = self.get_main_axis_size(placeable.width(), placeable.height());
                count += 1;
            }
            arrangement.arrange(
                self.density,
                container.0,
                &main_sizes[..count],
                &mut main_positions[..count],
            );
            for ((placeable, data), &main_pos) in measured(children).zip(&main_positions[..count]) {
                self.push_placement(
                    placeable,
                    data,
                    (main_pos, container.1, container.2, size.width),
                    placements,
                );
            }
        }
        Some(size.into())
    }

    #[inline]
    fn cross_axis_position(
        &self,
        placeable: &cranpose_ui_layout::Placeable,
        parent_data: FlexParentData,
        container_cross: f32,
        before_baseline: f32,
    ) -> f32 {
        if self.axis == Axis::Horizontal && parent_data.row_baseline {
            return first_baseline(placeable).map_or(0.0, |baseline| before_baseline - baseline);
        }
        let alignment = match self.axis {
            Axis::Horizontal => parent_data
                .row_alignment
                .map_or(self.cross_axis_alignment, Into::into),
            Axis::Vertical => parent_data
                .column_alignment
                .map_or(self.cross_axis_alignment, Into::into),
        };
        let child_cross = self.get_cross_axis_size(placeable.width(), placeable.height());
        if alignment == CrossAxisAlignment::Start
            && container_cross.is_finite()
            && child_cross.is_finite()
            && self.density > 0.0
            && self.density.is_finite()
        {
            return 0.0;
        }
        alignment.align(container_cross, child_cross, self.density)
    }
}

/// The parent main-axis max range over which a held child keeps its size
/// after `fixed_space` taken by the children before it, with `spacing`
/// still fitting after it.
fn child_main_range(
    child_max: cranpose_ui_layout::BoundRange,
    max_main: f32,
    fixed_space: f32,
    child_main: f32,
    spacing: f32,
) -> Option<cranpose_ui_layout::BoundRange> {
    use cranpose_ui_layout::BoundRange;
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

/// The weight of a child that shares the main axis by weight.
fn child_weight(measurable: MeasurableRef<'_>) -> Option<f32> {
    let data = measurable.flex_parent_data();
    data.has_weight().then_some(data.weight)
}

/// The measured children with their parent data: every child, once both
/// measuring passes ran, since each child is fixed or weighted.
fn measured(
    children: &[FlexChild],
) -> impl Iterator<Item = (&cranpose_ui_layout::Placeable, FlexParentData)> {
    children
        .iter()
        .filter_map(|child| Some((child.placeable.as_ref()?, child.data)))
}

#[derive(Clone, Copy)]
enum ChildIntrinsic {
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
        use cranpose_ui_layout::{AxisHold, BoundRange, ConstraintsHold};
        if measurables.is_empty() {
            return empty_layout_hold(constraints, size);
        }
        let (_, max_main, _, _) = self.get_axis_constraints(constraints);
        let spacing = self.get_spacing();
        let mut main = BoundRange::ANY;
        let mut cross = BoundRange::ANY;
        let mut fixed_space = 0.0_f32;
        let mut total_main = 0.0_f32;
        let mut cross_size = 0.0_f32;
        for measurable in measurables {
            if measurable.flex_parent_data().has_weight() {
                return None;
            }
            let (child, hold) = measurable.measured_hold()?;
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
        total_main += spacing * (measurables.len() - 1) as f32;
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

    fn measure_into(
        &self,
        _scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        placements.clear();
        if measurables.is_empty() {
            let (width, height) = constraints.constrain(0.0, 0.0);
            return crate::modifier::Size { width, height }.into();
        }
        if let Some(result) =
            self.try_measure_small_unweighted(measurables, constraints, placements)
        {
            return result;
        }

        let (min_main, max_main, min_cross, max_cross) = self.get_axis_constraints(constraints);
        let spacing = self.get_spacing();

        let mut lists = SpareFlexLists::take();
        let children = &mut lists.children;
        let mut has_weighted = false;
        children.reserve(measurables.len());
        for child in measurables {
            let data = child.flex_parent_data();
            if data.has_weight() {
                has_weighted = true;
            }
            children.push(FlexChild {
                data,
                placeable: None,
            });
        }
        let (fixed_space, fixed_main, mut max_cross_size, has_baseline) =
            self.measure_fixed_children(measurables, children, (max_main, max_cross), spacing);

        let num_children = measurables.len();
        let total_spacing = if num_children > 1 {
            spacing * (num_children - 1) as f32
        } else {
            0.0
        };

        if has_weighted {
            max_cross_size = max_cross_size.max(self.measure_weighted_children(
                measurables,
                children,
                (max_main, max_cross),
                (fixed_space, spacing),
            ));
        }

        let (measured_main, before_baseline, after_baseline) = if has_weighted || has_baseline {
            self.measured_extents(children)
        } else {
            (fixed_main, 0.0, 0.0)
        };
        let (arrangement, container, size) = self.resolve_container(
            (min_main, max_main, min_cross, max_cross),
            (
                measured_main + total_spacing,
                max_cross_size,
                before_baseline,
                after_baseline,
            ),
        );
        self.place_children(arrangement, container, &mut lists, placements);
        SpareFlexLists::give(lists);
        size.into()
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => {
                self.intrinsic_main_size(measurables, height, ChildIntrinsic::MinWidth)
            }
            Axis::Vertical => self.intrinsic_cross_size(
                measurables,
                height,
                ChildIntrinsic::MaxHeight,
                ChildIntrinsic::MinWidth,
            ),
        }
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => {
                self.intrinsic_main_size(measurables, height, ChildIntrinsic::MaxWidth)
            }
            Axis::Vertical => self.intrinsic_cross_size(
                measurables,
                height,
                ChildIntrinsic::MaxHeight,
                ChildIntrinsic::MaxWidth,
            ),
        }
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.intrinsic_cross_size(
                measurables,
                width,
                ChildIntrinsic::MaxWidth,
                ChildIntrinsic::MinHeight,
            ),
            Axis::Vertical => {
                self.intrinsic_main_size(measurables, width, ChildIntrinsic::MinHeight)
            }
        }
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        match self.axis {
            Axis::Horizontal => self.intrinsic_cross_size(
                measurables,
                width,
                ChildIntrinsic::MaxWidth,
                ChildIntrinsic::MaxHeight,
            ),
            Axis::Vertical => {
                self.intrinsic_main_size(measurables, width, ChildIntrinsic::MaxHeight)
            }
        }
    }
}
