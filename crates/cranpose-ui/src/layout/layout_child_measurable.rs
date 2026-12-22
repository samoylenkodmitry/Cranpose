//! The children of a layout node as the node's measure policy sees them:
//! each child's measure, intrinsic sizes and parent data, through the record
//! its parent keeps of it in the child's parts, with the pass that measures
//! the parent.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_layout::{
    AlignmentLines, Constraints, ConstraintsHold, FlexParentData, MeasurableList, Measurables,
    ParentData,
};

use super::{
    LayoutBuilderState, ModifierChainInputs, core::Placeable, layout_child_measure_state::ChildList,
};
use crate::{modifier::Size, thread_state, widgets::nodes::IntrinsicKind};

// The children a node's measure policy measures, with the pass that measures
// the node: reads directly from the parent's pinned `ChildList` slice without
// borrowing `ChildSpanPool` or `PartsSlab` per child.
pub(super) struct ChildMeasurableList<'a> {
    children: ChildList<'a>,
    pass: &'a Rc<LayoutBuilderState>,
}

impl<'a> ChildMeasurableList<'a> {
    pub(super) fn new(children: ChildList<'a>, pass: &'a Rc<LayoutBuilderState>) -> Self {
        Self { children, pass }
    }

    // The children the node's measure policy measures: all of them but a
    // window root's popup layer.
    pub(super) fn measurables(&self, chain: &ModifierChainInputs) -> Measurables<'_> {
        if self.children.is_empty() {
            return Measurables::empty();
        }
        let children = Measurables::new(self);
        if chain.window_root && self.popup_layer().is_some() {
            children.take(children.len() - 1)
        } else {
            children
        }
    }

    // A window root's popup layer: the index of its last child, when that
    // child is one. The child's data is read through `Any`, whose methods run
    // no code of the app: callers look for the layer under the runtime
    // state's borrow.
    pub(super) fn popup_layer(&self) -> Option<usize> {
        if !self.children.has_parent_data() {
            return None;
        }
        let last = self.children.len().checked_sub(1)?;
        let child = self.children.live_child(last)?;
        let record = child.parts().record();
        if !record.has_parent_data() {
            return None;
        }
        thread_state::with_state(|state| record.is_window_popup_layer_in(state, child.index()))
            .then_some(last)
    }

    // How many state reads the pass has kept.
    fn reads_seen(&self) -> usize {
        self.pass.context.measure_reads.seen()
    }

    fn intrinsic(
        &self,
        index: usize,
        kind: IntrinsicKind,
        constraints: Constraints,
        extent: fn(Size) -> f32,
    ) -> f32 {
        let Some(child) = self.children.live_child(index) else {
            return 0.0;
        };
        let parts = child.parts();
        let record = parts.record();
        if record.measures() {
            record.set_read_intrinsics(true);
        }
        let cache = parts.cache();
        if !record.force_remeasure()
            && let Some(value) = cache.get_intrinsic(&kind)
        {
            return value;
        }
        let seen = self.reads_seen();
        let value = match parts.layout_intrinsic(self.pass, kind) {
            Some(value) => value,
            None => parts
                .measure_cached(self.pass, child, constraints)
                .map_or(0.0, |node| extent(node.size_for_parent())),
        };
        // A value that read a state holds only while the state does: the
        // measure that asked for it keeps the read and asks again, as
        // Compose, which keeps no intrinsic sizes, does.
        if child.is_live() && self.reads_seen() == seen {
            cache.store_intrinsic(kind, value);
        }
        value
    }
}

// Each method reads the child's parts at `index` and runs the child's code
// right there: one call through the list's table a child method.
impl MeasurableList for ChildMeasurableList<'_> {
    fn len(&self) -> usize {
        self.children.len()
    }

    fn measure(&self, index: usize, constraints: Constraints) -> Placeable {
        let Some(child) = self.children.live_child(index) else {
            return Placeable::value(0.0, 0.0, NodeId::default());
        };
        let parts = child.parts();
        let measured = parts.measure_cached(self.pass, child, constraints);
        let (measured_size, size_for_parent) = measured.as_ref().map_or(
            (
                Size {
                    width: 0.0,
                    height: 0.0,
                },
                Size {
                    width: 0.0,
                    height: 0.0,
                },
            ),
            |measured| (measured.size, measured.size_for_parent()),
        );
        let child_id = parts.record().child_id();
        if child.is_live() {
            if parts.layout_state().size() != measured_size
                && let Some(layout_state) = parts.layout_node_state()
            {
                layout_state.set_size(Some(child_id), measured_size, &self.pass.context);
            }
            parts.record().set_measured_this_pass(measured.is_some());
        }
        let alignment_lines = measured
            .as_ref()
            .map_or_else(AlignmentLines::default, |node| {
                node.alignment_lines_for_parent()
            });

        Placeable::value(size_for_parent.width, size_for_parent.height, child_id)
            .with_alignment_lines(alignment_lines)
    }

    fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
        let child = self.children.live_child(index)?;
        let parts = child.parts();
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_size_and_hold()
    }

    fn min_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self.intrinsic(
            index,
            IntrinsicKind::MinWidth(height),
            Constraints {
                min_width: 0.0,
                max_width: f32::INFINITY,
                min_height: height,
                max_height: height,
            },
            |size| size.width,
        )
    }

    fn max_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self.intrinsic(
            index,
            IntrinsicKind::MaxWidth(height),
            Constraints {
                min_width: 0.0,
                max_width: f32::INFINITY,
                min_height: 0.0,
                max_height: height,
            },
            |size| size.width,
        )
    }

    fn min_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self.intrinsic(
            index,
            IntrinsicKind::MinHeight(width),
            Constraints {
                min_width: width,
                max_width: width,
                min_height: 0.0,
                max_height: f32::INFINITY,
            },
            |size| size.height,
        )
    }

    fn max_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self.intrinsic(
            index,
            IntrinsicKind::MaxHeight(width),
            Constraints {
                min_width: 0.0,
                max_width: width,
                min_height: 0.0,
                max_height: f32::INFINITY,
            },
            |size| size.height,
        )
    }

    fn flex_parent_data(&self, index: usize) -> Option<FlexParentData> {
        if !self.children.has_parent_data() {
            return None;
        }
        let child = self.children.live_child(index)?;
        let record = child.parts().record();
        if !record.has_parent_data() {
            return None;
        }
        thread_state::with_state(|state| record.flex_parent_data_in(state, child.index()))
    }

    fn parent_data(&self, index: usize) -> ParentData {
        if !self.children.has_parent_data() {
            return ParentData::default();
        }
        let Some(child) = self.children.live_child(index) else {
            return ParentData::default();
        };
        let record = child.parts().record();
        if !record.has_parent_data() {
            return ParentData::default();
        }
        thread_state::with_state(|state| record.parent_data_in(state, child.index()))
    }
}
