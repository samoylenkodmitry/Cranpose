//! A child of a layout node as the node's measure policy sees it: its
//! measure, intrinsic sizes and parent data, through the record its parent
//! keeps of it in the child's parts, with the pass that measures the parent.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_layout::{
    AlignmentLines, Constraints, FlexParentData, MeasurableList, Measurables, ParentData,
};

use super::{
    LayoutBuilderState, ModifierChainInputs,
    core::{Measurable, Placeable},
};
use crate::{
    modifier::Size,
    widgets::nodes::{IntrinsicKind, LayoutParts},
};

// A parent's entry for one child in one pass: the child's parts, which hold
// the parent's record of the child, and the pass that measures the parent.
// The parent's measure policy measures it.
pub(super) struct LayoutChildMeasurable<'a> {
    parts: &'a LayoutParts,
    pass: &'a Rc<LayoutBuilderState>,
}

impl<'a> LayoutChildMeasurable<'a> {
    pub(super) fn new(parts: &'a LayoutParts, pass: &'a Rc<LayoutBuilderState>) -> Self {
        Self { parts, pass }
    }

    // The child the entry measures.
    pub(super) fn child_id(&self) -> NodeId {
        self.parts.record().child_id()
    }

    // How many state reads the pass has kept.
    fn reads_seen(&self) -> usize {
        self.pass.context.measure_reads.seen()
    }

    fn intrinsic(
        &self,
        kind: IntrinsicKind,
        constraints: Constraints,
        extent: fn(Size) -> f32,
    ) -> f32 {
        let parts = self.parts;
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
                .map_or(0.0, |node| extent(node.size_for_parent())),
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

impl Measurable for LayoutChildMeasurable<'_> {
    fn measured_hold(&self) -> Option<(Size, cranpose_ui_layout::ConstraintsHold)> {
        if !self.parts.record().measured_this_pass() {
            return None;
        }
        self.parts.held_size_and_hold()
    }

    fn measure(&self, constraints: Constraints) -> Placeable {
        let parts = self.parts;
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
            |measured| (measured.size, measured.size_for_parent()),
        );
        let child_id = self.child_id();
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

    fn min_intrinsic_width(&self, height: f32) -> f32 {
        self.intrinsic(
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

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        self.intrinsic(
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

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic(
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

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic(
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

    fn flex_parent_data(&self) -> Option<FlexParentData> {
        self.parts.record().flex_parent_data()
    }

    fn parent_data(&self) -> ParentData {
        self.parts.record().parent_data()
    }
}

// The children a node's measure policy measures, in a list lent by the
// measure's `MeasureChildren` until the measure ends.
pub(super) struct ChildMeasurableList<'a, 'r> {
    list: Vec<PassChild<'a>>,
    room: &'r mut MeasureChildren,
}

impl<'a> ChildMeasurableList<'a, '_> {
    // The children the node's measure policy measures: all of them but a
    // window root's popup layer.
    pub(super) fn measurables(&self, chain: &ModifierChainInputs) -> Measurables<'_> {
        if self.list.is_empty() {
            return Measurables::empty();
        }
        let children = Measurables::new(self);
        if chain.window_root && self.popup_layer().is_some() {
            children.take(children.len() - 1)
        } else {
            children
        }
    }

    // A window root's popup layer: its last child, when that child is one.
    // The child's data is read through `Any`, whose methods run no code of
    // the app: callers look for the layer under the runtime state's borrow.
    pub(super) fn popup_layer(&self) -> Option<&LayoutChildMeasurable<'a>> {
        match self.list.last()? {
            PassChild::Bound(last) if last.parts.record().is_window_popup_layer() => Some(last),
            _ => None,
        }
    }
}

impl MeasurableList for ChildMeasurableList<'_, '_> {
    fn len(&self) -> usize {
        self.list.len()
    }

    fn get(&self, index: usize) -> Option<&dyn Measurable> {
        match self.list.get(index)? {
            PassChild::Bound(child) => Some(child as &dyn Measurable),
            PassChild::Id(_) => None,
        }
    }
}

impl Drop for ChildMeasurableList<'_, '_> {
    fn drop(&mut self) {
        if self.list.capacity() != 0 {
            self.room.keep(std::mem::take(&mut self.list));
        }
    }
}

// One child of a measure: its id while the measure binds the node's
// children, then its entry for the node's measure policy.
enum PassChild<'a> {
    Id(NodeId),
    Bound(LayoutChildMeasurable<'a>),
}

const _: () = assert!(
    size_of::<PassChild<'static>>() <= 16,
    "a child of a measure stays at most 16 B"
);

// The children of one measure, in one list kept empty between measures:
// their ids, which the measure binds, then their entries, which the
// node's measure policy measures.
#[derive(Default)]
pub(super) struct MeasureChildren(Vec<PassChild<'static>>);

impl MeasureChildren {
    pub(super) fn set_ids(&mut self, ids: impl ExactSizeIterator<Item = NodeId>) {
        self.0.clear();
        self.0.reserve(ids.len());
        self.0.extend(ids.map(PassChild::Id));
    }

    pub(super) fn id_count(&self) -> usize {
        self.0.len()
    }

    // The ids `set_ids` took.
    pub(super) fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.0.iter().filter_map(|child| match child {
            PassChild::Id(id) => Some(*id),
            PassChild::Bound(_) => None,
        })
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    // The entries of `children`, which `pass` measures, in place of the ids.
    // A node with no children, as most are, leaves the list as it is.
    pub(super) fn lend<'a>(
        &mut self,
        children: &'a [Rc<LayoutParts>],
        pass: &'a Rc<LayoutBuilderState>,
    ) -> ChildMeasurableList<'a, '_> {
        let mut list = Vec::new();
        if !children.is_empty() {
            list = std::mem::take(&mut self.0);
            list.clear();
            list.extend(
                children
                    .iter()
                    .map(|parts| PassChild::Bound(LayoutChildMeasurable::new(parts, pass))),
            );
        }
        ChildMeasurableList { list, room: self }
    }

    // Keeps the room of `list`, emptied, for children of any borrow: an
    // empty list collected in place keeps its allocation.
    fn keep(&mut self, mut list: Vec<PassChild<'_>>) {
        list.clear();
        self.0 = list
            .into_iter()
            .map(|_| -> PassChild<'static> { unreachable!("the list is empty") })
            .collect();
    }
}
