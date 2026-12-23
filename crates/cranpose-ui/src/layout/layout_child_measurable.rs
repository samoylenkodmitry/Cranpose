//! The children of a layout node as the node's measure policy sees them:
//! each child's measure, intrinsic sizes and parent data, through the record
//! its parent keeps of it in the child's parts, with the pass that measures
//! the parent.

use std::rc::Rc;

use cranpose_ui_layout::{
    AlignmentLines, Constraints, ConstraintsHold, FlexParentData, MeasurableList, Measurables,
    ParentData,
};

use super::{LayoutBuilderState, ModifierChainInputs, core::Placeable};
use crate::{
    modifier::Size,
    widgets::nodes::{IntrinsicKind, LayoutParts},
};

// The children a node's measure policy measures, with the pass that measures
// the node: a list on the stack of the node's measure, over the child parts
// the node's runtime state holds.
pub(super) struct ChildMeasurableList<'a> {
    children: &'a [Rc<LayoutParts>],
    pass: &'a Rc<LayoutBuilderState>,
}

impl<'a> ChildMeasurableList<'a> {
    pub(super) fn new(children: &'a [Rc<LayoutParts>], pass: &'a Rc<LayoutBuilderState>) -> Self {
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
        let last = self.children.last()?;
        last.record()
            .is_window_popup_layer()
            .then_some(self.children.len() - 1)
    }

    // How many state reads the pass has kept.
    fn reads_seen(&self) -> usize {
        self.pass.context.measure_reads.seen()
    }

    fn intrinsic(
        &self,
        parts: &LayoutParts,
        kind: IntrinsicKind,
        constraints: Constraints,
        extent: fn(Size) -> f32,
    ) -> f32 {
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
                .measure_cached(self.pass, constraints)
                .map_or(0.0, |node| extent(node.own_size_for_parent())),
        };
        // A value that read a state holds only while the state does: the
        // measure that asked for it keeps the read and asks again, as
        // Compose, which keeps no intrinsic sizes, does.
        if self.reads_seen() == seen {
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
        let parts = &*self.children[index];
        let measured = parts.measure_cached(self.pass, constraints);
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
            |measured| (measured.size, measured.size_for_parent(constraints)),
        );
        let child_id = parts.record().child_id();
        if parts.layout_state().size() != measured_size
            && let Some(layout_state) = parts.layout_node_state()
        {
            layout_state.set_size(Some(child_id), measured_size, &self.pass.context);
        }
        let alignment_lines = measured
            .as_ref()
            .map_or_else(AlignmentLines::default, |node| {
                node.alignment_lines_for_parent()
            });
        parts.record().set_measured_this_pass(measured.is_some());

        Placeable::value(size_for_parent.width, size_for_parent.height, child_id)
            .with_alignment_lines(alignment_lines)
    }

    fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
        let parts = &self.children[index];
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_size_and_hold()
    }

    fn min_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self.intrinsic(
            &self.children[index],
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
            &self.children[index],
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
            &self.children[index],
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
            &self.children[index],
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
        self.children[index].record().flex_parent_data()
    }

    fn parent_data(&self, index: usize) -> ParentData {
        self.children[index].record().parent_data()
    }
}
