// What the scene builder reads of a layout node in the applier: its layout,
// its modifier slices and its children in the order they draw.

use std::{any::Any, borrow::Borrow};

use cranpose_core::{Applier, MemoryApplier, Node, NodeId};
use cranpose_ui::{LayoutNode, Point, Size, SubcomposeLayoutNode, widgets::LayoutState};
use cranpose_ui_graphics::shared_sort;

use super::{Level, SlicesView, SnapshotNodeData};

pub(super) fn read_placed_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    level: Level,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    read_node_data(applier, node_id, |data| Some(read(placed(data, level)?)))?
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
    let node: &dyn Any = applier.get_ref(node_id).ok()?;
    if let Some(node) = node.downcast_ref::<LayoutNode>() {
        if node.is_window_root() {
            return None;
        }
        return node.with_layout_state(PlacedGeometry::of_placed);
    }
    PlacedGeometry::of_placed(&node.downcast_ref::<SubcomposeLayoutNode>()?.layout_state())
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

// `read_node_data` with the slices of the node collected first when they
// went stale.
#[inline]
fn read_fresh_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>) -> R,
) -> Option<R> {
    let (node, applier) = match ReadNode::of(applier.get_ref(node_id).ok()?)? {
        fresh if !fresh.slices_stale() => (fresh, &*applier),
        _ => collect_in_place(applier, node_id)?,
    };
    erased_node_data(node, applier, |data, _| read(data))
}

// The node `node_id`, whose slices went stale since they were collected,
// with its slices collected in the applier, and the applier.
#[cold]
#[inline(never)]
fn collect_in_place(
    applier: &mut MemoryApplier,
    node_id: NodeId,
) -> Option<(ReadNode<'_>, &MemoryApplier)> {
    collect_slices(applier.get_mut(node_id).ok()?);
    let applier: &MemoryApplier = applier;
    Some((ReadNode::of(applier.get_ref(node_id).ok()?)?, applier))
}

// A node the scene builder reads, by its kind.
#[derive(Clone, Copy)]
enum ReadNode<'a> {
    Layout(&'a LayoutNode),
    Subcompose(&'a SubcomposeLayoutNode),
}

impl<'a> ReadNode<'a> {
    #[inline]
    fn of(node: &'a dyn Any) -> Option<Self> {
        if let Some(node) = node.downcast_ref::<LayoutNode>() {
            return Some(Self::Layout(node));
        }
        node.downcast_ref::<SubcomposeLayoutNode>()
            .map(Self::Subcompose)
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

// Collects the slices of `node` when they went stale.
#[inline]
fn collect_slices(node: &mut dyn Node) {
    let node = node.as_any_mut();
    if let Some(node) = node.downcast_mut::<LayoutNode>() {
        node.update_modifier_slices();
    } else if let Some(node) = node.downcast_mut::<SubcomposeLayoutNode>() {
        node.update_modifier_slices();
    }
}

// Reads the node `node_id` lent out of `applier`, so that `read` reaches the
// other nodes through the applier, as a parent that lowers its children does.
pub(super) fn lend_node_data<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(SnapshotNodeData<'_>, &mut MemoryApplier) -> R,
) -> Option<R> {
    let mut lent = applier.lend(node_id)?;
    let (node, applier) = lent.parts();
    let node = match ReadNode::of(&*node)? {
        fresh if !fresh.slices_stale() => fresh,
        _ => collect_in_hand(node)?,
    };
    erased_node_data(node, applier, read)
}

// `node`, whose slices went stale since they were collected, with its
// slices collected.
#[cold]
#[inline(never)]
fn collect_in_hand(node: &mut dyn Node) -> Option<ReadNode<'_>> {
    collect_slices(node);
    let node: &dyn Any = node;
    ReadNode::of(node)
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
    let node = match node {
        ReadNode::Layout(node) => {
            let places_by_z =
                || node.with_layout_state(LayoutState::places_children_with_z_index);
            let z_order = z_ordered_children(applier.borrow(), places_by_z, node.children());
            let slices = node.modifier_slices();
            let data = SnapshotNodeData {
                layout_state: node.layout_state(),
                modifier_slices: SlicesView::of(&slices),
                children: z_order.as_deref().unwrap_or_else(|| node.children()),
                window_root: node.is_window_root(),
            };
            return Some(read(data, applier));
        }
        ReadNode::Subcompose(node) => node,
    };
    let layout_state = node.layout_state();
    let slices = node.modifier_slices();
    node.with_active_children(|children| {
        let places_by_z = || layout_state.places_children_with_z_index();
        let z_order = z_ordered_children(applier.borrow(), places_by_z, children);
        let data = SnapshotNodeData {
            layout_state,
            modifier_slices: SlicesView::of(&slices),
            children: z_order.as_deref().unwrap_or(children),
            window_root: false,
        };
        Some(read(data, applier))
    })
}

#[inline]
fn z_ordered_children(
    applier: &MemoryApplier,
    places_by_z: impl FnOnce() -> bool,
    children: &[NodeId],
) -> Option<Vec<NodeId>> {
    if children.len() < 2 || !cranpose_ui::z_index_in_use() {
        return None;
    }
    z_sorted_children(applier, places_by_z, children)
}

#[inline(never)]
fn z_sorted_children(
    applier: &MemoryApplier,
    places_by_z: impl FnOnce() -> bool,
    children: &[NodeId],
) -> Option<Vec<NodeId>> {
    if !cranpose_ui::z_index_modifier_in_use() && !places_by_z() {
        return None;
    }
    let mut previous = f32::NEG_INFINITY;
    let in_order = children.iter().all(|&child| {
        let z_index = node_z_index(applier, child);
        let ordered = z_index >= previous;
        previous = z_index;
        ordered
    });
    if in_order {
        return None;
    }
    let mut ordered: Vec<(f32, NodeId)> = children
        .iter()
        .map(|&child| (node_z_index(applier, child), child))
        .collect();
    shared_sort::sort_by(&mut ordered, |a, b| a.0.total_cmp(&b.0));
    Some(ordered.into_iter().map(|(_, child)| child).collect())
}

fn node_z_index(applier: &MemoryApplier, node_id: NodeId) -> f32 {
    let Ok(node) = applier.get_ref(node_id) else {
        return 0.0;
    };
    let node: &dyn Any = node;
    if let Some(node) = node.downcast_ref::<LayoutNode>() {
        return node.modifier_slices().z_index() + node.with_layout_state(LayoutState::z_index);
    }
    node.downcast_ref::<SubcomposeLayoutNode>()
        .map_or(0.0, |node| {
            node.modifier_slices().z_index() + node.layout_state().z_index()
        })
}
