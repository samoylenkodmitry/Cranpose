use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{
    float::{at_least, at_most},
    whole,
};
use cranpose_ui_layout::{
    Axis, BoundRange, Constraints, ConstraintsHold, FlexParentData, Measurables, Placement,
};

use super::{
    CrossAxisAlignment, FlexMeasurePolicy,
    place::{snapped_cross_offset_scaled, unsnapped_cross_offset},
};
use crate::{
    layout::{
        LayoutBuilderState,
        alignment_line_reads::lines_of_node,
        core::{LinearArrangement, Placeable},
        direct_chain::AskHold,
        layout_child_measurable::ChildMeasurableList,
        layout_child_measure_state::{ChildPass, ChildStates, InParent},
        modifier_chain_measure::Outcome,
        policies::pixel_grid::PixelGrid,
    },
    modifier::{Point, Size},
    widgets::nodes::{LayoutParts, MeasuredHold},
};

pub(crate) struct DirectFlexParent<'a> {
    pub(in crate::layout) parent_id: NodeId,
    pub(in crate::layout) parent_parts: &'a LayoutParts,
    pub(in crate::layout) children: ChildStates<'a>,
    pub(in crate::layout) pass: &'a Rc<LayoutBuilderState>,
    pub(in crate::layout) start_revision: u32,
    pub(in crate::layout) read_mask: u32,
}

pub(crate) struct DirectFlexMeasurement {
    pub(in crate::layout) size: Size,
    pub(in crate::layout) outcome: Outcome,
}

impl DirectFlexParent<'_> {
    #[inline]
    fn flex_parent_data_if_present_of(&self, child: &LayoutParts) -> Option<FlexParentData> {
        ChildMeasurableList::flex_parent_data_if_present_of(self.pass, child)
    }

    #[inline]
    fn flex_parent_data_of(&self, child: &LayoutParts) -> FlexParentData {
        ChildMeasurableList::flex_parent_data_of(self.pass, child)
    }

    #[inline]
    fn measure_child_parts(&self, parts: &Rc<LayoutParts>, constraints: Constraints) -> Placeable {
        let Some(size) = parts.measure_cached(self.pass, ChildPass::Measure, constraints) else {
            return ChildMeasurableList::unmeasured_child(self.pass, parts, ChildPass::Measure);
        };
        Placeable::value(size.width, size.height, parts.record().child_id())
            .with_alignment_lines_from(lines_of_node)
    }

    #[inline]
    fn measure_child_size(
        &self,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
    ) -> (NodeId, Size) {
        if let Some(size) = parts.measure_cached(self.pass, ChildPass::Measure, constraints) {
            (NodeId::default(), size)
        } else {
            self.unmeasured_child_size(parts)
        }
    }

    #[cold]
    #[inline(never)]
    fn unmeasured_child_size(&self, parts: &Rc<LayoutParts>) -> (NodeId, Size) {
        let placeable = ChildMeasurableList::unmeasured_child(self.pass, parts, ChildPass::Measure);
        (
            placeable.node_id(),
            Size {
                width: placeable.width(),
                height: placeable.height(),
            },
        )
    }

    #[inline]
    fn measured_hold_of(&self, parts: &LayoutParts) -> Option<(Size, ConstraintsHold)> {
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_size_and_hold()
    }

    #[inline]
    fn measured_max_ranges_of(&self, parts: &LayoutParts) -> Option<(BoundRange, BoundRange)> {
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_max_ranges()
    }

    #[inline]
    fn has_sized_hold_of(&self, parts: &LayoutParts) -> bool {
        parts.record().measured_this_pass() && parts.cache().has_sized_hold()
    }

    #[inline]
    fn is_discarded(&self) -> bool {
        self.pass.has_child_error() || self.parent_parts.cache().revision() != self.start_revision
    }

    #[inline]
    fn place_child_parts(&self, child: &LayoutParts, x: f32, y: f32) {
        let record = child.record();
        if let Some(bits) = record.measured_flags_word()
            && child.cache().has_plain_zero_offset()
        {
            child.place_at_zero_z(
                self.parent_id,
                record.child_id(),
                Point { x, y },
                self.pass.context(),
            );
            record.settle_placed_from(bits, self.read_mask);
            return;
        }
        self.place_child_parts_slow(child, x, y);
    }

    #[cold]
    #[inline(never)]
    fn place_child_parts_slow(&self, child: &LayoutParts, x: f32, y: f32) {
        let record = child.record();
        let Some(offset) = record
            .measured_this_pass()
            .then(|| child.cache().held_offset())
            .flatten()
        else {
            self.place_unmeasured_child(child);
            return;
        };
        let child_id = record.child_id();
        let position = Point {
            x: x + offset.x,
            y: y + offset.y,
        };
        child.place_at_zero_z(self.parent_id, child_id, position, self.pass.context());
        record.settle(InParent::Placed, self.read_mask);
    }

    #[cold]
    #[inline(never)]
    fn place_unmeasured_child(&self, child: &LayoutParts) {
        let record = child.record();
        if !record.measured_this_pass() {
            child.unplace(self.pass.context());
        }
        record.settle(InParent::Nowhere, self.read_mask);
    }

    #[inline]
    fn finish_z_index(&self) {
        self.parent_parts
            .layout_state()
            .set_places_children_with_z_index(false);
    }
}

trait DirectFlexChildren<'a>: Copy {
    fn len(&self) -> usize;
    fn child(&self, index: usize) -> &'a Rc<LayoutParts>;
}

impl<'a> DirectFlexChildren<'a> for &'a [Rc<LayoutParts>] {
    #[inline]
    fn len(&self) -> usize {
        <[Rc<LayoutParts>]>::len(self)
    }

    #[inline]
    fn child(&self, index: usize) -> &'a Rc<LayoutParts> {
        &self[index]
    }
}

// One copy of the measure for the boards, whose images and instruction caches
// are small.
#[cfg(target_os = "espidf")]
impl<'a> DirectFlexChildren<'a> for ChildStates<'a> {
    #[inline]
    fn len(&self) -> usize {
        ChildStates::len(*self)
    }

    #[inline]
    fn child(&self, index: usize) -> &'a Rc<LayoutParts> {
        self.at(index)
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
impl<'a> DirectFlexChildren<'a> for [&'a Rc<LayoutParts>; 2] {
    #[inline]
    fn len(&self) -> usize {
        2
    }

    #[inline]
    fn child(&self, index: usize) -> &'a Rc<LayoutParts> {
        debug_assert!(index < 2, "two-child flex index out of range");
        if index == 0 { self[0] } else { self[1] }
    }
}

#[derive(Clone, Copy)]
struct DirectFlexCursor<'a, C> {
    direct: &'a DirectFlexParent<'a>,
    children: C,
}

pub(super) trait FlexSource: Copy {
    fn len(self) -> usize;

    #[inline]
    fn is_empty(self) -> bool {
        self.len() == 0
    }

    fn flex_parent_data(self, index: usize) -> FlexParentData;
    #[inline]
    fn flex_parent_data_if_present(self, index: usize) -> Option<FlexParentData> {
        Some(self.flex_parent_data(index))
    }
    fn measure(self, index: usize, constraints: Constraints) -> Placeable;
    #[inline]
    fn measure_size(self, index: usize, constraints: Constraints) -> (NodeId, Size) {
        let placeable = self.measure(index, constraints);
        (
            placeable.node_id(),
            Size {
                width: placeable.width(),
                height: placeable.height(),
            },
        )
    }
    fn measured_hold(self, index: usize) -> Option<(Size, ConstraintsHold)>;
    #[inline]
    fn measured_max_ranges(self, index: usize) -> Option<(BoundRange, BoundRange)> {
        self.measured_hold(index)
            .map(|(_, hold)| (hold.width.max, hold.height.max))
    }
    #[inline]
    fn has_sized_hold(self, _index: usize) -> bool {
        false
    }
}

impl FlexSource for Measurables<'_> {
    #[inline]
    fn len(self) -> usize {
        Measurables::len(self)
    }

    #[inline]
    fn flex_parent_data(self, index: usize) -> FlexParentData {
        self.at(index).flex_parent_data()
    }

    #[inline]
    fn measure(self, index: usize, constraints: Constraints) -> Placeable {
        self.at(index).measure(constraints)
    }

    #[inline]
    fn measured_hold(self, index: usize) -> Option<(Size, ConstraintsHold)> {
        self.at(index).measured_hold()
    }
}

impl<'a, C: DirectFlexChildren<'a>> FlexSource for DirectFlexCursor<'a, C> {
    #[inline]
    fn len(self) -> usize {
        self.children.len()
    }

    #[inline]
    fn flex_parent_data(self, index: usize) -> FlexParentData {
        self.direct.flex_parent_data_of(self.children.child(index))
    }

    #[inline]
    fn flex_parent_data_if_present(self, index: usize) -> Option<FlexParentData> {
        self.direct
            .flex_parent_data_if_present_of(self.children.child(index))
    }

    #[inline]
    fn measure(self, index: usize, constraints: Constraints) -> Placeable {
        self.direct
            .measure_child_parts(self.children.child(index), constraints)
    }

    #[inline]
    fn measure_size(self, index: usize, constraints: Constraints) -> (NodeId, Size) {
        self.direct
            .measure_child_size(self.children.child(index), constraints)
    }

    #[inline]
    fn measured_hold(self, index: usize) -> Option<(Size, ConstraintsHold)> {
        self.direct.measured_hold_of(self.children.child(index))
    }

    #[inline]
    fn measured_max_ranges(self, index: usize) -> Option<(BoundRange, BoundRange)> {
        self.direct
            .measured_max_ranges_of(self.children.child(index))
    }

    #[inline]
    fn has_sized_hold(self, index: usize) -> bool {
        self.direct.has_sized_hold_of(self.children.child(index))
    }
}

pub(super) trait PlacementSink {
    fn clear(&mut self);
    fn reserve(&mut self, len: usize);
    fn place(&mut self, index: usize, node_id: NodeId, x: f32, y: f32);
    fn is_discarded(&self) -> bool;
    fn finish(&self);
}

impl PlacementSink for Vec<Placement> {
    #[inline]
    fn clear(&mut self) {
        Self::clear(self);
    }

    #[inline]
    fn reserve(&mut self, len: usize) {
        Self::reserve(self, len);
    }

    #[inline]
    fn place(&mut self, _index: usize, node_id: NodeId, x: f32, y: f32) {
        self.push(Placement::new(node_id, x, y, 0.0));
    }

    #[inline]
    fn is_discarded(&self) -> bool {
        false
    }

    #[inline]
    fn finish(&self) {}
}

impl<'a, C: DirectFlexChildren<'a>> PlacementSink for DirectFlexCursor<'a, C> {
    #[inline]
    fn clear(&mut self) {}

    #[inline]
    fn reserve(&mut self, _len: usize) {}

    #[expect(
        clippy::inline_always,
        reason = "keeps index bounds elimination at the placement loop and shares place_child_parts"
    )]
    #[inline(always)]
    fn place(&mut self, index: usize, _node_id: NodeId, x: f32, y: f32) {
        self.direct
            .place_child_parts(self.children.child(index), x, y);
    }

    #[inline]
    fn is_discarded(&self) -> bool {
        self.direct.is_discarded()
    }

    #[inline]
    fn finish(&self) {
        self.direct.finish_z_index();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "direct flex measure-and-settle lives in direct.rs"
)]
impl FlexMeasurePolicy {
    // Straight-line measure and settlement for two plain unweighted children
    // (no flex parent data, LTR, snapped pixel grid, `Start` or `SpacedBy`),
    // avoiding the `FlexMeasuredChild` stack array and placement loops.
    #[cfg(not(target_os = "espidf"))]
    #[inline]
    fn measure_two_plain(
        &self,
        direct: &DirectFlexParent<'_>,
        [first, second]: [&Rc<LayoutParts>; 2],
        grid: PixelGrid,
        constraints: Constraints,
        ask_hold: AskHold,
        out_hold: &mut MeasuredHold,
    ) -> DirectFlexMeasurement {
        let bounds = self.get_axis_constraints(constraints);
        let (spacing_px, spacing) = self.resolve_spacing(grid);
        let main_bounded = bounds.1.is_finite();
        let avail0 = if main_bounded {
            at_least(bounds.1, 0.0)
        } else {
            bounds.1
        };
        let (_, s0) =
            direct.measure_child_size(first, self.make_constraints(0.0, avail0, 0.0, bounds.3));
        let (m0, cr0) = (
            self.get_main_axis_size(s0.width, s0.height),
            self.get_cross_axis_size(s0.width, s0.height),
        );
        let spacing_after0 = if main_bounded {
            at_least(at_most(avail0 - m0, spacing), 0.0)
        } else {
            spacing
        };
        let fixed_space = m0 + spacing_after0;
        let avail1 = if main_bounded {
            at_least(bounds.1 - fixed_space, 0.0)
        } else {
            bounds.1
        };
        let (_, s1) =
            direct.measure_child_size(second, self.make_constraints(0.0, avail1, 0.0, bounds.3));
        let (m1, cr1) = (
            self.get_main_axis_size(s1.width, s1.height),
            self.get_cross_axis_size(s1.width, s1.height),
        );
        let total_main = (m0 + m1) + spacing;
        let max_cross_size = at_least(cr1, at_least(cr0, 0.0));
        let (arrangement, container, size) =
            self.resolve_container(bounds, (total_main, max_cross_size, 0.0, 0.0));
        if direct.is_discarded() {
            return DirectFlexMeasurement {
                size,
                outcome: Outcome::Discarded,
            };
        }
        if ask_hold == AskHold::Compute {
            let actual = Size {
                width: container.0,
                height: container.1,
            };
            let natural = Size {
                width: total_main,
                height: max_cross_size,
            };
            *out_hold = if actual == natural {
                if main_bounded
                    && bounds.1 >= 0.0
                    && m0 >= 0.0
                    && m1 >= 0.0
                    && cr0 >= 0.0
                    && cr1 >= 0.0
                    && bounds.1 - m0 >= spacing
                    && bounds.1 - fixed_space >= m1
                    && fixed_space + m1 <= total_main
                    && first.cache().has_sized_hold()
                    && second.cache().has_sized_hold()
                {
                    MeasuredHold::Sized
                } else if let (Some(r0), Some(r1)) = (
                    direct.measured_max_ranges_of(first),
                    direct.measured_max_ranges_of(second),
                ) {
                    self.measure_hold_for_two([r0, r1], [m0, m1], (bounds.1, spacing), size)
                } else {
                    MeasuredHold::None
                }
            } else {
                MeasuredHold::None
            };
        }
        self.place_two_plain(
            direct,
            [first, second],
            arrangement,
            (grid, spacing_px, container.0, container.1),
            ([m0, m1], [cr0, cr1]),
        );
        direct.finish_z_index();
        DirectFlexMeasurement {
            size,
            outcome: Outcome::Stands,
        }
    }

    #[cfg(not(target_os = "espidf"))]
    #[inline]
    fn place_two_plain(
        &self,
        direct: &DirectFlexParent<'_>,
        [first, second]: [&Rc<LayoutParts>; 2],
        arrangement: LinearArrangement,
        (grid, spacing_px, container_main, container_cross): (PixelGrid, f32, f32, f32),
        ([m0, m1], [cr0, cr1]): ([f32; 2], [f32; 2]),
    ) {
        let (p0_main, p1_main) = match arrangement {
            LinearArrangement::Start => {
                let cursor_px = grid.to_px_snapped(m0);
                let pos1_px = if cursor_px < whole::WHOLE_FROM {
                    cursor_px
                } else {
                    whole::floor(cursor_px + 0.5)
                };
                (0.0, grid.px_to_dp_snapped(pos1_px))
            }
            LinearArrangement::SpacedBy(_) => {
                let total_px = grid.to_px_snapped(container_main);
                let s0_px = grid.to_px_snapped(m0);
                let pos0_px = at_most(total_px - s0_px, 0.0);
                let end0_px = pos0_px + s0_px;
                let occ1_px = end0_px + at_most(total_px - end0_px, spacing_px);
                let s1_px = grid.to_px_snapped(m1);
                let pos1_px = at_most(total_px - s1_px, occ1_px);
                (
                    grid.px_to_dp_snapped(pos0_px),
                    grid.px_to_dp_snapped(pos1_px),
                )
            }
            _ => unreachable!("measure_two_plain only accepts Start or SpacedBy"),
        };
        let (p0_cross, p1_cross) = if self.cross_axis_alignment == CrossAxisAlignment::Start {
            (0.0, 0.0)
        } else if container_cross.is_finite() && (cr0 * 0.0 + cr1 * 0.0) == 0.0 {
            let container_cross_px = grid.to_px_snapped(container_cross);
            let scale = if self.cross_axis_alignment == CrossAxisAlignment::Center {
                0.5
            } else {
                1.0
            };
            (
                snapped_cross_offset_scaled(
                    cr0,
                    (container_cross, container_cross_px),
                    grid,
                    scale,
                ),
                snapped_cross_offset_scaled(
                    cr1,
                    (container_cross, container_cross_px),
                    grid,
                    scale,
                ),
            )
        } else {
            (
                unsnapped_cross_offset(self.cross_axis_alignment, cr0, container_cross),
                unsnapped_cross_offset(self.cross_axis_alignment, cr1, container_cross),
            )
        };
        match self.axis {
            Axis::Horizontal => {
                direct.place_child_parts(first, p0_main, p0_cross);
                direct.place_child_parts(second, p1_main, p1_cross);
            }
            Axis::Vertical => {
                direct.place_child_parts(first, p0_cross, p0_main);
                direct.place_child_parts(second, p1_cross, p1_main);
            }
        }
    }

    #[cfg(not(target_os = "espidf"))]
    #[inline]
    fn two_plain_grid(&self, first: &LayoutParts, second: &LayoutParts) -> Option<PixelGrid> {
        if self.layout_direction.is_rtl()
            || !matches!(
                self.main_axis_arrangement,
                LinearArrangement::Start | LinearArrangement::SpacedBy(_)
            )
            || !ChildMeasurableList::has_no_flex_parent_data(first)
            || !ChildMeasurableList::has_no_flex_parent_data(second)
        {
            return None;
        }
        let grid = PixelGrid::new(self.density);
        grid.is_snapped().then_some(grid)
    }

    #[cfg(not(target_os = "espidf"))]
    #[inline(never)]
    fn measure_and_settle_general(
        &self,
        direct: &DirectFlexParent<'_>,
        constraints: Constraints,
        ask_hold: AskHold,
        out_hold: &mut MeasuredHold,
    ) -> DirectFlexMeasurement {
        let hold_slot = (ask_hold == AskHold::Compute).then_some(out_hold);
        let (measurement, outcome) = match direct.children {
            ChildStates::Slice(children) => {
                let mut cursor = DirectFlexCursor { direct, children };
                self.measure_flex_core(cursor, constraints, &mut cursor, hold_slot)
            }
            #[cfg(not(target_arch = "wasm32"))]
            ChildStates::Two(first, second) => {
                let mut cursor = DirectFlexCursor {
                    direct,
                    children: [first, second],
                };
                self.measure_flex_core(cursor, constraints, &mut cursor, hold_slot)
            }
        };
        DirectFlexMeasurement {
            size: measurement.size,
            outcome,
        }
    }

    pub(in crate::layout) fn measure_and_settle(
        &self,
        direct: &DirectFlexParent<'_>,
        constraints: Constraints,
        ask_hold: AskHold,
        out_hold: &mut MeasuredHold,
    ) -> DirectFlexMeasurement {
        #[cfg(not(target_os = "espidf"))]
        {
            let pair = match direct.children {
                #[cfg(not(target_arch = "wasm32"))]
                ChildStates::Two(first, second) => Some([first, second]),
                ChildStates::Slice([first, second]) => Some([first, second]),
                _ => None,
            };
            if let Some([first, second]) = pair
                && let Some(grid) = self.two_plain_grid(first, second)
            {
                return self.measure_two_plain(
                    direct,
                    [first, second],
                    grid,
                    constraints,
                    ask_hold,
                    out_hold,
                );
            }
            self.measure_and_settle_general(direct, constraints, ask_hold, out_hold)
        }
        #[cfg(target_os = "espidf")]
        {
            let hold_slot = (ask_hold == AskHold::Compute).then_some(out_hold);
            let mut cursor = DirectFlexCursor {
                direct,
                children: direct.children,
            };
            let (measurement, outcome) =
                self.measure_flex_core(cursor, constraints, &mut cursor, hold_slot);
            DirectFlexMeasurement {
                size: measurement.size,
                outcome,
            }
        }
    }
}
