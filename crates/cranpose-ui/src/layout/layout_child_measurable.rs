//! The children of a layout node as the node's measure policy sees them:
//! each child's measure, intrinsic sizes and parent data, through the record
//! its parent keeps of it in the child's parts, with the pass that measures
//! the parent.

use std::rc::Rc;

use cranpose_ui_layout::{
    Constraints, ConstraintsHold, FlexParentData, HeldIntrinsic, MeasurableList, Measurables,
    ParentData,
};

use super::{
    LayoutBuilderState, ModifierChainInputs,
    alignment_line_reads::lines_of_node,
    core::Placeable,
    layout_child_measure_state::{
        ChildPass, ChildStates, FLAG_HAS_FLEX_DATA, FLAG_HAS_PARENT_DATA, FLAG_PARENT_DATA_DIRTY,
        FLAG_UNIT_WEIGHT, UNIT_WEIGHT,
    },
};
use crate::{
    modifier::Size,
    widgets::nodes::{IntrinsicKind, LayoutParts},
};

// The children a node's measure policy measures, with the pass that measures
// the node: a list on the stack of the node's measure, over the child parts
// the node's runtime state holds.
pub(in crate::layout) struct ChildMeasurableList<'a> {
    children: ChildStates<'a>,
    pass: &'a Rc<LayoutBuilderState>,
    pass_kind: ChildPass,
}

impl<'a> ChildMeasurableList<'a> {
    pub(super) fn new(
        children: ChildStates<'a>,
        pass: &'a Rc<LayoutBuilderState>,
        pass_kind: ChildPass,
    ) -> Self {
        Self {
            children,
            pass,
            pass_kind,
        }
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
        let bits = last.record().flags_word();
        if (bits & (FLAG_HAS_PARENT_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return None;
        }
        self.popup_layer_slow(last)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn synced_record<'b>(
        pass: &Rc<LayoutBuilderState>,
        child: &'b LayoutParts,
    ) -> &'b super::LayoutChildMeasureState {
        let record = child.record();
        if record.parent_data_dirty() {
            pass.refresh_child_parent_data(child);
        }
        record
    }

    #[cfg(not(target_os = "espidf"))]
    #[inline]
    pub(in crate::layout) fn has_no_flex_parent_data(child: &LayoutParts) -> bool {
        (child.record().flags_word() & (FLAG_HAS_FLEX_DATA | FLAG_PARENT_DATA_DIRTY)) == 0
    }

    #[inline]
    pub(in crate::layout) fn flex_parent_data_if_present_of(
        pass: &Rc<LayoutBuilderState>,
        child: &LayoutParts,
    ) -> Option<FlexParentData> {
        let bits = child.record().flags_word();
        if (bits & (FLAG_HAS_FLEX_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return None;
        }
        if (bits & (FLAG_PARENT_DATA_DIRTY | FLAG_UNIT_WEIGHT)) == FLAG_UNIT_WEIGHT {
            return Some(UNIT_WEIGHT);
        }
        Some(Self::flex_parent_data_slow_of(pass, child))
    }

    #[inline]
    pub(in crate::layout) fn flex_parent_data_of(
        pass: &Rc<LayoutBuilderState>,
        child: &LayoutParts,
    ) -> FlexParentData {
        Self::flex_parent_data_if_present_of(pass, child).unwrap_or_default()
    }

    #[cold]
    #[inline(never)]
    fn flex_parent_data_slow_of(
        pass: &Rc<LayoutBuilderState>,
        child: &LayoutParts,
    ) -> FlexParentData {
        Self::synced_record(pass, child).flex_parent_data()
    }

    #[cold]
    #[inline(never)]
    fn popup_layer_slow(&self, last: &LayoutParts) -> Option<usize> {
        Self::synced_record(self.pass, last)
            .is_window_popup_layer()
            .then_some(self.children.len() - 1)
    }

    #[cold]
    #[inline(never)]
    fn parent_data_slow(&self, child: &LayoutParts) -> ParentData {
        Self::synced_record(self.pass, child).parent_data()
    }

    // A child whose measure failed takes no room.
    #[cold]
    #[inline(never)]
    pub(in crate::layout) fn unmeasured_child(
        pass: &Rc<LayoutBuilderState>,
        parts: &LayoutParts,
        pass_kind: ChildPass,
    ) -> Placeable {
        let record = parts.record();
        if let Some(layout_state) = parts.layout_node_state() {
            layout_state.set_size(Some(record.child_id()), Size::default(), &pass.context);
        }
        if pass_kind == ChildPass::Measure {
            record.set_measured_this_pass(false);
        }
        Placeable::value(0.0, 0.0, record.child_id())
    }

    // How many state reads the pass has kept.
    fn reads_seen(&self) -> usize {
        self.pass.context.measure_reads.seen()
    }

    fn intrinsic_with_range(&self, parts: &Rc<LayoutParts>, kind: IntrinsicKind) -> HeldIntrinsic {
        let record = parts.record();
        if self.pass_kind == ChildPass::Measure {
            record.set_read_intrinsics_this_pass();
        }
        let cache = parts.cache();
        let clean = cache.is_clean_for_pass(self.pass.cache_floor);
        if clean {
            if let Some(hit) = cache.intrinsic_range(kind) {
                return hit;
            }
        } else {
            parts.activate_if_stale(self.pass);
        }
        let seen = self.reads_seen();
        let held = match parts.layout_intrinsic_range(self.pass, kind) {
            Some(held) => held,
            None => {
                let (constraints, extent): (Constraints, fn(Size) -> f32) = match kind {
                    IntrinsicKind::MinWidth(height) => (
                        Constraints {
                            min_width: 0.0,
                            max_width: f32::INFINITY,
                            min_height: height,
                            max_height: height,
                        },
                        |size| size.width,
                    ),
                    IntrinsicKind::MaxWidth(height) => (
                        Constraints {
                            min_width: 0.0,
                            max_width: f32::INFINITY,
                            min_height: 0.0,
                            max_height: height,
                        },
                        |size| size.width,
                    ),
                    IntrinsicKind::MinHeight(width) => (
                        Constraints {
                            min_width: width,
                            max_width: width,
                            min_height: 0.0,
                            max_height: f32::INFINITY,
                        },
                        |size| size.height,
                    ),
                    IntrinsicKind::MaxHeight(width) => (
                        Constraints {
                            min_width: 0.0,
                            max_width: width,
                            min_height: 0.0,
                            max_height: f32::INFINITY,
                        },
                        |size| size.height,
                    ),
                };
                let size = parts
                    .measure_cached(self.pass, ChildPass::Intrinsics, constraints)
                    .map_or(0.0, extent);
                HeldIntrinsic::exact(size, kind.cross())
            }
        };
        // A value that read a state holds only while the state does: the
        // measure that asked for it keeps the read and asks again, as
        // Compose, which keeps no intrinsic sizes, does. An unclean node never
        // adds to a cached list, only records that a parent read its intrinsics.
        if self.reads_seen() == seen {
            if clean {
                cache.store_intrinsic_range(kind, held);
            } else {
                cache.mark_intrinsics_read();
            }
        }
        held
    }
}

// Each method reads the child's parts at `index` and runs the child's code
// right there: one call through the list's table a child method.
impl MeasurableList for ChildMeasurableList<'_> {
    fn len(&self) -> usize {
        self.children.len()
    }

    fn measure(&self, index: usize, constraints: Constraints) -> Placeable {
        let parts = &self.children[index];
        let Some(size) = parts.measure_cached(self.pass, self.pass_kind, constraints) else {
            return Self::unmeasured_child(self.pass, parts, self.pass_kind);
        };
        Placeable::value(size.width, size.height, parts.record().child_id())
            .with_alignment_lines_from(lines_of_node)
    }

    fn measured_hold(&self, index: usize) -> Option<(Size, ConstraintsHold)> {
        let parts = &self.children[index];
        if !parts.record().measured_this_pass() {
            return None;
        }
        parts.held_size_and_hold()
    }

    fn min_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self.intrinsic_with_range(&self.children[index], IntrinsicKind::MinWidth(height))
            .size
    }

    fn max_intrinsic_width(&self, index: usize, height: f32) -> f32 {
        self.intrinsic_with_range(&self.children[index], IntrinsicKind::MaxWidth(height))
            .size
    }

    fn min_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self.intrinsic_with_range(&self.children[index], IntrinsicKind::MinHeight(width))
            .size
    }

    fn max_intrinsic_height(&self, index: usize, width: f32) -> f32 {
        self.intrinsic_with_range(&self.children[index], IntrinsicKind::MaxHeight(width))
            .size
    }

    fn intrinsic_range(&self, index: usize, kind: IntrinsicKind) -> HeldIntrinsic {
        self.intrinsic_with_range(&self.children[index], kind)
    }

    fn flex_parent_data(&self, index: usize) -> FlexParentData {
        Self::flex_parent_data_of(self.pass, &self.children[index])
    }

    fn parent_data(&self, index: usize) -> ParentData {
        let child = &self.children[index];
        let bits = child.record().flags_word();
        if (bits & (FLAG_HAS_PARENT_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return ParentData::default();
        }
        self.parent_data_slow(child)
    }
}
