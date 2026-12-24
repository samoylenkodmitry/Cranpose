// What the scene builder reads of a layout node in the applier: its layout,
// its modifier slices and its children in the order they draw.

use std::{any::Any, borrow::Borrow};

use cranpose_core::{MemoryApplier, NodeId, TypedNodes};
use cranpose_ui::{LayoutNode, Point, Size, SubcomposeLayoutNode, widgets::LayoutState};
use cranpose_ui_graphics::shared_sort;

use super::{Level, SnapshotNodeData};

#[derive(Clone, Copy)]
pub(super) enum SnapshotChildren<'a> {
    Packed(cranpose_ui::widgets::nodes::ChildIds<'a>),
    Slice(&'a [NodeId]),
}

impl SnapshotChildren<'_> {
    #[inline]
    pub(super) fn len(self) -> usize {
        match self {
            Self::Packed(ids) => ids.len(),
            Self::Slice(ids) => ids.len(),
        }
    }

    #[inline]
    pub(super) fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub(super) fn get(self, index: usize) -> Option<NodeId> {
        match self {
            Self::Packed(ids) => ids.get(index),
            Self::Slice(ids) => ids.get(index).copied(),
        }
    }

    #[inline]
    pub(super) fn for_each(self, mut visit: impl FnMut(NodeId)) {
        match self {
            Self::Packed(ids) => ids.iter().for_each(visit),
            Self::Slice(ids) => ids.iter().copied().for_each(&mut visit),
        }
    }

    #[inline]
    pub(super) fn extend_into(self, out: &mut Vec<NodeId>) {
        out.reserve(self.len());
        self.for_each(|id| out.push(id));
    }

    #[cfg(test)]
    pub(super) fn to_vec(self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.len());
        self.extend_into(&mut out);
        out
    }

    #[cfg(test)]
    pub(super) fn slice_ptr(self) -> Option<*const NodeId> {
        match self {
            Self::Slice(ids) => Some(ids.as_ptr()),
            Self::Packed(_) => None,
        }
    }
}

pub(super) fn read_placed_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    level: Level,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    return read_fresh_placed_node_data(applier, node_id, level, read);
    #[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
    {
        read_node_data(applier, node_id, |data| Some(read(placed(data, level)?)))?
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
#[inline]
fn read_fresh_placed_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    level: Level,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    if let Some(node) = applier.typed_mut::<LayoutNode>(node_id) {
        let window_root = node.is_window_root();
        if window_root && level == Level::Child {
            return None;
        }
        let mut layout_state = node.layout_state();
        if !layout_state.is_placed() {
            return None;
        }
        if window_root {
            layout_state = layout_state.at_origin();
        }
        let needs_z = node.children().len() >= 2
            && cranpose_ui::z_index_in_use()
            && (cranpose_ui::z_index_modifier_in_use()
                || node.with_layout_state(LayoutState::places_children_with_z_index));
        if !needs_z {
            let (slices, children) = node.refresh_scene_slices_and_children();
            let data = SnapshotNodeData {
                layout_state,
                modifier_slices: slices.as_slices(),
                children: SnapshotChildren::Packed(children),
                window_root,
            };
            return Some(read(data));
        }
        if node.modifier_slices_stale() {
            node.update_modifier_slices();
        }
        let node = applier.typed_ref::<LayoutNode>(node_id)?;
        return erased_node_data(ReadNode::Layout(node), &*applier, |data, _| {
            Some(read(placed(data, level)?))
        })?;
    }
    read_fresh_subcompose_node_data(applier, node_id, |data| Some(read(placed(data, level)?)))?
}

// `data` as its parent lowers it at `level`: a window root lowers alone, at
// the origin; `None` when the node is not placed.
fn placed(mut data: SnapshotNodeData<'_>, level: Level) -> Option<SnapshotNodeData<'_>> {
    if data.window_root {
        if level == Level::Child {
            return None;
        }
        data.layout_state = data.layout_state.at_origin();
    }
    data.layout_state.is_placed().then_some(data)
}

#[derive(Clone, Copy)]
pub(super) struct PlacedGeometry {
    pub(super) position: Point,
    pub(super) size: Size,
}

impl PlacedGeometry {
    fn of_placed(state: &LayoutState) -> Option<Self> {
        state.is_placed().then(|| Self {
            position: state.position(),
            size: state.size(),
        })
    }
}

pub(super) fn placed_child_geometry(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<PlacedGeometry> {
    placed_geometry(ReadNode::in_applier(applier, node_id)?)
}

// `placed_child_geometry` of one of a run of nodes, such as the children of
// one node, whose layout nodes `layouts` reads.
pub(super) fn placed_geometry_in(
    layouts: &mut TypedNodes<'_, LayoutNode>,
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<PlacedGeometry> {
    let node = match layouts.get(node_id) {
        Some(node) => ReadNode::Layout(node),
        None => ReadNode::Subcompose(applier.typed_ref::<SubcomposeLayoutNode>(node_id)?),
    };
    placed_geometry(node)
}

fn placed_geometry(node: ReadNode<'_>) -> Option<PlacedGeometry> {
    match node {
        ReadNode::Layout(node) if node.is_window_root() => None,
        ReadNode::Layout(node) => node.with_layout_state(PlacedGeometry::of_placed),
        ReadNode::Subcompose(node) => PlacedGeometry::of_placed(&node.layout_state()),
    }
}

pub(super) fn read_node_data_with_applier<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>, &MemoryApplier) -> R,
) -> Option<R> {
    let node = ReadNode::in_applier(applier, node_id)?;
    if node.slices_stale() {
        return read_collected_with_applier(applier, node_id, read);
    }
    erased_node_data(node, &*applier, read)
}

#[cold]
#[inline(never)]
fn read_collected_with_applier<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>, &MemoryApplier) -> R,
) -> Option<R> {
    let mut read = Some(read);
    let mut out = None;
    read_collected_with_applier_erased(applier, node_id, &mut |data, applier| {
        if let Some(read) = read.take() {
            out = Some(read(data, applier));
        }
    });
    out
}

#[cold]
#[inline(never)]
fn read_collected_with_applier_erased(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: &mut dyn FnMut(SnapshotNodeData<'_>, &MemoryApplier),
) {
    if let Some(node) = applier.typed_mut::<LayoutNode>(node_id) {
        node.update_modifier_slices();
    } else if let Some(node) = applier.typed_mut::<SubcomposeLayoutNode>(node_id) {
        node.update_modifier_slices();
    } else {
        return;
    }
    let Some(node) = ReadNode::in_applier(applier, node_id) else {
        return;
    };
    let _: Option<()> = node_data(node, &*applier, read);
}

pub(super) fn read_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    return read_fresh_node_data(applier, node_id, read);
    #[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
    {
        let mut read = Some(read);
        let mut out = None;
        read_node_data_erased(applier, node_id, &mut |data| {
            if let Some(read) = read.take() {
                out = Some(read(data));
            }
        });
        out
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
#[inline(never)]
fn read_node_data_erased(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: &mut dyn FnMut(SnapshotNodeData<'_>),
) {
    let _: Option<()> = read_fresh_node_data(applier, node_id, read);
}

// `read_node_data` of the node, updating its slices in place when stale in
// one `MemoryApplier` lookup whenever children need no z-index sorting.
#[inline]
fn read_fresh_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    if let Some(node) = applier.typed_mut::<LayoutNode>(node_id) {
        let needs_z = node.children().len() >= 2
            && cranpose_ui::z_index_in_use()
            && (cranpose_ui::z_index_modifier_in_use()
                || node.with_layout_state(LayoutState::places_children_with_z_index));
        if !needs_z {
            let layout_state = node.layout_state();
            let window_root = node.is_window_root();
            let (slices, children) = node.refresh_scene_slices_and_children();
            let data = SnapshotNodeData {
                layout_state,
                modifier_slices: slices.as_slices(),
                children: SnapshotChildren::Packed(children),
                window_root,
            };
            return Some(read(data));
        }
        if node.modifier_slices_stale() {
            node.update_modifier_slices();
        }
        let node = applier.typed_ref::<LayoutNode>(node_id)?;
        return erased_node_data(ReadNode::Layout(node), &*applier, |data, _| read(data));
    }
    read_fresh_subcompose_node_data(applier, node_id, read)
}

#[cold]
#[inline(never)]
fn read_fresh_subcompose_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    let mut read = Some(read);
    let mut out = None;
    read_fresh_subcompose_node_data_erased(applier, node_id, &mut |data| {
        if let Some(read) = read.take() {
            out = Some(read(data));
        }
    });
    out
}

#[cold]
#[inline(never)]
fn read_fresh_subcompose_node_data_erased(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: &mut dyn FnMut(SnapshotNodeData<'_>),
) {
    let Some(node) = applier.typed_mut::<SubcomposeLayoutNode>(node_id) else {
        return;
    };
    if node.modifier_slices_stale() {
        node.update_modifier_slices();
    }
    let Some(node) = applier.typed_ref::<SubcomposeLayoutNode>(node_id) else {
        return;
    };
    let _: Option<()> = node_data(ReadNode::Subcompose(node), &*applier, |data, _| read(data));
}

// A node the scene builder reads, by its kind.
#[derive(Clone, Copy)]
enum ReadNode<'a> {
    Layout(&'a LayoutNode),
    Subcompose(&'a SubcomposeLayoutNode),
}

impl<'a> ReadNode<'a> {
    #[inline]
    fn in_applier(applier: &'a MemoryApplier, node_id: NodeId) -> Option<Self> {
        if let Some(node) = applier.typed_ref::<LayoutNode>(node_id) {
            return Some(Self::Layout(node));
        }
        applier
            .typed_ref::<SubcomposeLayoutNode>(node_id)
            .map(Self::Subcompose)
    }

    #[inline(never)]
    fn of_mut(node: &'a mut dyn Any) -> Option<Self> {
        if node.is::<LayoutNode>() {
            let node = node
                .downcast_mut::<LayoutNode>()
                .expect("checked LayoutNode");
            node.update_modifier_slices();
            return Some(Self::Layout(node));
        }
        let node = node.downcast_mut::<SubcomposeLayoutNode>()?;
        node.update_modifier_slices();
        Some(Self::Subcompose(node))
    }

    // Whether the slices of the node went stale since they were collected.
    #[inline]
    fn slices_stale(self) -> bool {
        match self {
            Self::Layout(node) => node.modifier_slices_stale(),
            Self::Subcompose(node) => node.modifier_slices_stale(),
        }
    }
}

// Reads the node `node_id` lent out of `applier`, so that `read` reaches the
// other nodes through the applier, as a parent that lowers its children does.
pub(super) fn lend_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>, &mut MemoryApplier) -> R,
) -> Option<R> {
    let mut read = Some(read);
    if let Some(result) = applier.with_lent_typed::<LayoutNode, _>(node_id, |node, applier| {
        if node.modifier_slices_stale() {
            node.update_modifier_slices();
        }
        erased_node_data(ReadNode::Layout(node), applier, read.take()?)
    }) {
        return result;
    }
    if let Some(result) =
        applier.with_lent_typed::<SubcomposeLayoutNode, _>(node_id, |node, applier| {
            if node.modifier_slices_stale() {
                node.update_modifier_slices();
            }
            erased_node_data(ReadNode::Subcompose(node), applier, read.take()?)
        })
    {
        return result;
    }
    let mut lent = applier.lend(node_id)?;
    let (node, applier) = lent.parts();
    let node = ReadNode::of_mut(node.as_any_mut())?;
    erased_node_data(node, applier, read.take()?)
}

pub(super) fn lend_placed_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    level: Level,
    read: impl FnOnce(SnapshotNodeData<'_>, &mut MemoryApplier) -> R,
) -> Option<R> {
    lend_node_data(applier, node_id, |data, applier| {
        let data = placed(data, level)?;
        Some(read(data, applier))
    })?
}

// `node_data` for `read`. On wasm32 and espidf the closure is erased, so that
// the scene builder's reads share one copy of the node read; on other native
// targets it stays generic, so that it inlines.
#[inline]
fn erased_node_data<A: Borrow<MemoryApplier>, R>(
    node: ReadNode<'_>,
    applier: A,
    read: impl FnOnce(SnapshotNodeData<'_>, A) -> R,
) -> Option<R> {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    return node_data(node, applier, read);
    #[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
    {
        let mut read = Some(read);
        let mut out = None;
        let mut invoke = |data: SnapshotNodeData<'_>, applier: A| {
            if let Some(read) = read.take() {
                out = Some(read(data, applier));
            }
        };
        let _: Option<()> = node_data(
            node,
            applier,
            &mut invoke as &mut dyn FnMut(SnapshotNodeData<'_>, A),
        );
        out
    }
}

// The data of `node`, read with `applier`, which serves the children's z
// order and goes to `read` with the data.
#[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
fn node_data<A: Borrow<MemoryApplier>, R>(
    node: ReadNode<'_>,
    applier: A,
    read: impl FnOnce(SnapshotNodeData<'_>, A) -> R,
) -> Option<R> {
    match node {
        ReadNode::Layout(node) => {
            let places_by_z = || node.with_layout_state(LayoutState::places_children_with_z_index);
            let packed = SnapshotChildren::Packed(node.children());
            let z_order = z_ordered_children(applier.borrow(), places_by_z, packed);
            let slices = node.scene_slices();
            let data = SnapshotNodeData {
                layout_state: node.layout_state(),
                modifier_slices: slices.as_slices(),
                children: z_order.as_deref().map_or(packed, SnapshotChildren::Slice),
                window_root: node.is_window_root(),
            };
            Some(read(data, applier))
        }
        ReadNode::Subcompose(node) => {
            let layout_state = node.layout_state();
            let slices = node.scene_slices();
            node.with_active_children(|children| {
                let places_by_z = || layout_state.places_children_with_z_index();
                let slice = SnapshotChildren::Slice(children);
                let z_order = z_ordered_children(applier.borrow(), places_by_z, slice);
                let data = SnapshotNodeData {
                    layout_state,
                    modifier_slices: slices.as_slices(),
                    children: SnapshotChildren::Slice(z_order.as_deref().unwrap_or(children)),
                    window_root: false,
                };
                Some(read(data, applier))
            })
        }
    }
}

#[inline]
fn z_ordered_children(
    applier: &MemoryApplier,
    places_by_z: impl FnOnce() -> bool,
    children: SnapshotChildren<'_>,
) -> Option<Vec<NodeId>> {
    if children.len() < 2 || !cranpose_ui::z_index_in_use() {
        return None;
    }
    if !cranpose_ui::z_index_modifier_in_use() && !places_by_z() {
        return None;
    }
    z_sorted_children(applier, children)
}

#[inline(never)]
fn z_sorted_children(
    applier: &MemoryApplier,
    children: SnapshotChildren<'_>,
) -> Option<Vec<NodeId>> {
    let mut previous = f32::NEG_INFINITY;
    let mut in_order = true;
    children.for_each(|child| {
        if in_order {
            let z_index = node_z_index(applier, child);
            if z_index < previous {
                in_order = false;
            }
            previous = z_index;
        }
    });
    if in_order {
        return None;
    }
    let mut ordered = Vec::with_capacity(children.len());
    children.for_each(|child| ordered.push((node_z_index(applier, child), child)));
    shared_sort::sort_by(&mut ordered, |a, b| a.0.total_cmp(&b.0));
    Some(ordered.into_iter().map(|(_, child)| child).collect())
}

fn node_z_index(applier: &MemoryApplier, node_id: NodeId) -> f32 {
    match ReadNode::in_applier(applier, node_id) {
        Some(ReadNode::Layout(node)) => {
            node.scene_slices()
                .as_slices()
                .general()
                .map_or(0.0, cranpose_ui::ModifierNodeSlices::z_index)
                + node.with_layout_state(LayoutState::z_index)
        }
        Some(ReadNode::Subcompose(node)) => {
            node.scene_slices()
                .as_slices()
                .general()
                .map_or(0.0, cranpose_ui::ModifierNodeSlices::z_index)
                + node.layout_state().z_index()
        }
        None => 0.0,
    }
}
