use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_layout::{Constraints, ConstraintsHold, FlexParentData, Measurables, Placement};

use super::FlexMeasurePolicy;
use crate::{
    layout::{
        LayoutBuilderState,
        alignment_line_reads::lines_of_node,
        core::Placeable,
        direct_chain::AskHold,
        layout_child_measurable::ChildMeasurableList,
        layout_child_measure_state::{ChildPass, InParent},
        modifier_chain_measure::Outcome,
    },
    modifier::{Point, Size},
    widgets::nodes::LayoutParts,
};

pub(in crate::layout) struct DirectFlexParent<'a> {
    pub(in crate::layout) parent_id: NodeId,
    pub(in crate::layout) parent_parts: &'a LayoutParts,
    pub(in crate::layout) children: &'a [Rc<LayoutParts>],
    pub(in crate::layout) pass: &'a Rc<LayoutBuilderState>,
    pub(in crate::layout) start_revision: u32,
    pub(in crate::layout) read_mask: u32,
}

pub(in crate::layout) struct DirectFlexMeasurement {
    pub(in crate::layout) size: Size,
    pub(in crate::layout) hold: Option<ConstraintsHold>,
    pub(in crate::layout) outcome: Outcome,
}

impl DirectFlexParent<'_> {
    #[inline]
    fn flex_parent_data(&self, index: usize) -> FlexParentData {
        ChildMeasurableList::flex_parent_data_of(self.pass, &self.children[index])
    }

    #[inline]
    fn measure_child(&self, index: usize, constraints: Constraints) -> Placeable {
        let parts = &self.children[index];
        let Some(size) = parts.measure_cached(self.pass, ChildPass::Measure, constraints) else {
            return ChildMeasurableList::unmeasured_child(self.pass, parts, ChildPass::Measure);
        };
        let record = parts.record();
        record.set_measured_this_pass(true);
        Placeable::value(size.width, size.height, record.child_id())
            .with_alignment_lines_from(lines_of_node)
    }

    #[inline]
    fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
        let parts = &self.children[index];
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_size_and_hold()
    }

    #[inline]
    fn is_discarded(&self) -> bool {
        self.pass.has_child_error() || self.parent_parts.cache().revision() != self.start_revision
    }

    #[inline]
    fn place_child(&self, index: usize, x: f32, y: f32) {
        let child = &self.children[index];
        let record = child.record();
        let offset = if record.measured_this_pass() {
            child.cache().held_offset()
        } else {
            child.unplace(self.pass.context());
            None
        };
        let Some(offset) = offset else {
            record.settle(InParent::Nowhere, self.read_mask);
            return;
        };
        let child_id = record.child_id();
        let position = Point {
            x: x + offset.x,
            y: y + offset.y,
        };
        child.place_at(self.parent_id, child_id, position, 0.0, self.pass.context());
        record.settle(InParent::Placed, self.read_mask);
    }

    #[inline]
    fn finish_z_index(&self) {
        self.parent_parts
            .layout_state()
            .set_places_children_with_z_index(false);
    }
}

pub(super) trait FlexSource: Copy {
    fn len(self) -> usize;

    #[inline]
    fn is_empty(self) -> bool {
        self.len() == 0
    }

    fn flex_parent_data(self, index: usize) -> FlexParentData;
    fn measure(self, index: usize, constraints: Constraints) -> Placeable;
    fn measured_hold(self, index: usize) -> Option<(Size, ConstraintsHold)>;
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

impl FlexSource for &DirectFlexParent<'_> {
    #[inline]
    fn len(self) -> usize {
        self.children.len()
    }

    #[inline]
    fn flex_parent_data(self, index: usize) -> FlexParentData {
        DirectFlexParent::flex_parent_data(self, index)
    }

    #[inline]
    fn measure(self, index: usize, constraints: Constraints) -> Placeable {
        self.measure_child(index, constraints)
    }

    #[inline]
    fn measured_hold(self, index: usize) -> Option<(Size, ConstraintsHold)> {
        DirectFlexParent::measured_hold(self, index)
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

impl PlacementSink for &DirectFlexParent<'_> {
    #[inline]
    fn clear(&mut self) {}

    #[inline]
    fn reserve(&mut self, _len: usize) {}

    #[inline]
    fn place(&mut self, index: usize, _node_id: NodeId, x: f32, y: f32) {
        self.place_child(index, x, y);
    }

    #[inline]
    fn is_discarded(&self) -> bool {
        DirectFlexParent::is_discarded(self)
    }

    #[inline]
    fn finish(&self) {
        self.finish_z_index();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "direct flex measure-and-settle lives in direct.rs"
)]
impl FlexMeasurePolicy {
    pub(in crate::layout) fn measure_and_settle(
        &self,
        mut direct: &DirectFlexParent<'_>,
        constraints: Constraints,
        ask_hold: AskHold,
    ) -> DirectFlexMeasurement {
        let mut hold = None;
        let hold_slot = (ask_hold == AskHold::Compute).then_some(&mut hold);
        let (measurement, outcome) =
            self.measure_flex_core(direct, constraints, &mut direct, hold_slot);
        DirectFlexMeasurement {
            size: measurement.size,
            hold,
            outcome,
        }
    }
}
