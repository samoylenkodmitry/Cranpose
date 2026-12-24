use cranpose_core::{ApplierHandle, MemoryApplier, NodeError, NodeId};
use cranpose_foundation::SemanticsConfiguration;
use cranpose_ui_graphics::ProjectiveTransform;

use super::{
    borrowed_tree::BorrowedTree, layout_node_data::fresh_slices,
    live_layout_node::live_layout_node_cold as live_layout_node,
};
use crate::modifier::{Point, Rect};

// Where a node lies: its bounds as laid out, and what maps that layout to the
// window through the graphics layers round the node.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedBounds {
    // The bounds in the coordinates of the layout, before any layer.
    pub(crate) bounds: Rect,
    // Maps those coordinates to the window.
    pub(crate) to_window: ProjectiveTransform,
}

// A scroll container round a node.
pub(crate) struct ScrollContainer {
    // The node of the container.
    pub(crate) node: NodeId,
    // Tells the scrolled content from that of every other container.
    pub(crate) content: usize,
    // Whether the content comes to rest on whole items, as a pager does.
    pub(crate) rests_on_items: bool,
    // Where the container lies.
    pub(crate) place: PlacedBounds,
    // The semantics of the container, which hold its ranges and its action.
    pub(crate) semantics: SemanticsConfiguration,
}

// A node and the scroll containers round it.
pub(crate) struct ScrollPath {
    // Where the node lies.
    pub(crate) target: PlacedBounds,
    // The containers, the innermost first.
    pub(crate) containers: Vec<ScrollContainer>,
}

/// Proves that revealing `target` cannot scroll any ancestor in `root`'s surface.
///
/// This follows placed parent links without building snapshots. It returns
/// `true` only after reaching `root` without finding an ancestor scroll action.
/// Missing nodes, unsupported parent paths, inactive children, other windows and
/// scroll actions return `false`; callers must use their usual reveal handling.
/// Modal eligibility and geometry are left to that handling.
pub fn can_skip_scroll_reveal_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    target: NodeId,
) -> Result<bool, NodeError> {
    let mut tree = BorrowedTree::of(applier);
    let mut current = target;
    let mut child = None;
    for _ in 0..tree.capacity() {
        let Some(node) = live_layout_node(&tree, current).filter(|node| {
            node.state().is_placed()
                && (current == root || !node.is_window_root())
                && child.is_none_or(|child| node.contains_child(child))
        }) else {
            return Ok(false);
        };
        let parent = node.parent();
        if child.is_some() {
            let sources = node.semantics_sources();
            if tree
                .report(&sources)
                .is_some_and(|config| config.scroll_by.is_some())
            {
                return Ok(false);
            }
        }
        if current == root {
            return Ok(true);
        }
        let Some(parent) = placing_parent(&tree, parent)? else {
            return Ok(false);
        };
        child = Some(current);
        current = parent;
    }
    Ok(false)
}

// The node that placed a child of `parent`: a slot host of a subcompose node
// leaves that to its own parent.
fn placing_parent(
    tree: &MemoryApplier,
    parent: Option<NodeId>,
) -> Result<Option<NodeId>, NodeError> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    match tree.get_ref(parent) {
        Ok(node) if node.is_virtual() => Ok(node.parent()),
        Ok(_) => Ok(Some(parent)),
        Err(NodeError::Missing { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

// The scroll containers between `target` and `root`, the root of its window,
// with the place of each in the last layout.
//
// Answers `None` for a node that this window does not show, and for one on a
// mesh surface, which shows where the camera of its scene shows it.
pub(crate) fn scroll_path_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    target: NodeId,
) -> Result<Option<ScrollPath>, NodeError> {
    let mut tree = BorrowedTree::of(applier);
    let mut path = vec![target];
    while let Some(&last) = path.last().filter(|&&last| last != root) {
        let Some(node) = live_layout_node(&tree, last)
            .filter(|node| !node.is_window_root() && path.len() < tree.capacity())
        else {
            return Ok(None);
        };
        let Some(parent) = placing_parent(&tree, node.parent())? else {
            return Ok(None);
        };
        path.push(parent);
    }
    let mut origin = Point::default();
    let mut to_window = ProjectiveTransform::identity();
    let mut containers = Vec::new();
    let mut place = None;
    for id in path.into_iter().rev() {
        let Some(state) = live_layout_node(&tree, id)
            .filter(|node| node.is_placed() && !node.draws_on_mesh())
            .map(|node| node.state())
        else {
            return Ok(None);
        };
        if id != root {
            origin.x += state.position().x;
            origin.y += state.position().y;
        }
        let slices = fresh_slices(&mut tree, id);
        let Some(own) = slices.transform_to_window(Some(to_window), origin, state.size()) else {
            return Ok(None);
        };
        to_window = own;
        let bounds = PlacedBounds {
            bounds: Rect::from_origin_size(origin, state.size()),
            to_window,
        };
        place = Some(bounds);
        if id != target
            && slices.translated_content_context()
            && let Some(node) = live_layout_node(&tree, id)
            && let Some((content, rests_on_items)) =
                node.scrolled_content(|content| (content.identity(), content.rests_on_items()))
        {
            let sources = node.semantics_sources();
            containers.push(ScrollContainer {
                node: id,
                content,
                rests_on_items,
                place: bounds,
                semantics: tree.report(&sources).unwrap_or_default(),
            });
        }
        origin.x += state.content_offset().x;
        origin.y += state.content_offset().y;
    }
    containers.reverse();
    Ok(place.map(|target| ScrollPath { target, containers }))
}
