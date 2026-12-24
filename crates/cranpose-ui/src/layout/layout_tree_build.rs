//! Builds the [`LayoutTree`] that a debugger, a robot or a test reads.

use cranpose_core::{Applier, ApplierHandle, MemoryApplier, NodeError, NodeId};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{
    LayoutBox, LayoutTree, MeasuredNode,
    borrowed_tree::BorrowedTree,
    layout_node_data::{apply_parent_transform, snapshot_node_data},
    live_layout_node::live_layout_node,
    placed_children::PlacedChildren,
};
use crate::{
    modifier::{Point, Rect as GeometryRect},
    widgets::nodes::LayoutState,
};

/// Builds a layout snapshot from retained layout state in the live applier tree.
///
/// Renderers use retained node state directly. This function exists for debug,
/// robot, and tests that need an owned [`LayoutTree`] without forcing every
/// layout pass to allocate one.
pub fn build_layout_tree_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
) -> Result<Option<LayoutTree>, NodeError> {
    let tree = &mut BorrowedTree::of(applier);
    let origin = layout_tree_origin(live_layout_node(tree, root).map(|node| node.state()));
    let mut child_stack = Vec::new();
    place_layout_box(
        tree,
        root,
        origin,
        Some(ProjectiveTransform::identity()),
        &mut child_stack,
    )
    .map(|root| root.map(LayoutTree::new))
}

fn layout_tree_origin(root: Option<LayoutState>) -> Point {
    let Some(state) = root else {
        return Point::default();
    };
    let position = state.position();
    Point {
        x: -position.x,
        y: -position.y,
    }
}

/// Places `node_id`'s box and its subtree. `child_stack` is shared by the
/// whole walk: each node pushes its children above its parent's, reads them
/// from there while its descendants push and pop above them, and pops them
/// when done, so no node's child list is copied out of the applier.
fn place_layout_box(
    tree: &mut BorrowedTree<'_>,
    node_id: NodeId,
    parent_content_origin: Point,
    parent_transform: Option<ProjectiveTransform>,
    child_stack: &mut Vec<NodeId>,
) -> Result<Option<LayoutBox>, NodeError> {
    let first_child = child_stack.len();
    let Some(state) = live_layout_node(tree, node_id).map(|node| {
        let state = node.state();
        if state.is_placed() {
            node.extend_children(child_stack);
        }
        state
    }) else {
        return Ok(None);
    };
    if !state.is_placed() {
        return Ok(None);
    }

    let top_left = Point {
        x: parent_content_origin.x + state.position().x,
        y: parent_content_origin.y + state.position().y,
    };
    let (data, window_transform) =
        snapshot_node_data(tree, node_id, top_left, state.size(), parent_transform)?;
    let origin = apply_parent_transform(
        top_left,
        data.modifier_slices.placement_offset(),
        parent_transform,
    );
    let rect = GeometryRect::from_origin_size(origin, state.size());
    let child_origin = Point {
        x: top_left.x + state.content_offset().x,
        y: top_left.y + state.content_offset().y,
    };
    let end = child_stack.len();
    let mut children = Vec::with_capacity(end - first_child);
    for index in first_child..end {
        let child_id = child_stack[index];
        if crate::modifier::is_window_root(tree, child_id) {
            continue;
        }
        if let Some(child) =
            place_layout_box(tree, child_id, child_origin, window_transform, child_stack)?
        {
            children.push(child);
        }
    }
    child_stack.truncate(first_child);

    Ok(Some(LayoutBox {
        node_generation: tree.node_generation(node_id),
        ..LayoutBox::new(node_id, rect, state.content_offset(), data, children)
    }))
}

pub(super) fn build_layout_tree(
    tree: &mut BorrowedTree<'_>,
    node_id: NodeId,
    node: &MeasuredNode,
) -> Result<LayoutTree, NodeError> {
    fn place(
        tree: &mut BorrowedTree<'_>,
        node_id: NodeId,
        node: &MeasuredNode,
        origin: Point,
        parent_transform: Option<ProjectiveTransform>,
    ) -> Result<LayoutBox, NodeError> {
        let top_left = Point {
            x: origin.x + node.offset.x,
            y: origin.y + node.offset.y,
        };
        let rect = GeometryRect {
            x: top_left.x,
            y: top_left.y,
            width: node.size.width,
            height: node.size.height,
        };
        let (data, window_transform) =
            snapshot_node_data(tree, node_id, top_left, node.size, parent_transform)?;
        let placed = PlacedChildren::of(tree, node_id);
        let mut children = Vec::with_capacity(placed.len(tree));
        placed.visit(tree, |tree, child_id, offset, child| {
            if crate::modifier::is_window_root(tree, child_id) {
                return Ok(());
            }
            let child_origin = Point {
                x: top_left.x + offset.x,
                y: top_left.y + offset.y,
            };
            children.push(place(
                tree,
                child_id,
                child,
                child_origin,
                window_transform,
            )?);
            Ok(())
        })?;
        let content_offset =
            live_layout_node(tree, node_id).map_or_default(|node| node.state().content_offset());
        Ok(LayoutBox {
            node_generation: tree.node_generation(node_id),
            ..LayoutBox::new(node_id, rect, content_offset, data, children)
        })
    }

    Ok(LayoutTree::new(place(
        tree,
        node_id,
        node,
        Point { x: 0.0, y: 0.0 },
        Some(ProjectiveTransform::identity()),
    )?))
}
