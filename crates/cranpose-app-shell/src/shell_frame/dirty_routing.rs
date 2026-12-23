//! Which surface each dirty node of a frame goes to.

use cranpose_core::{
    MemoryApplier, NodeId, NodeMarks, SceneNodeAttachmentScratch,
    collections::{growth_slack::GrowthSlack, map::HashSet},
};
use cranpose_render_common::Renderer;
use cranpose_ui::{LayoutNode, MovedSceneNode};

use crate::{
    ShellApp,
    surface::{RootId, RootSurface, SceneRecords},
};

#[derive(Clone, Copy)]
pub(crate) enum SurfaceDirtyLane {
    Layout,
    Moved,
    Draw,
    LayerProperties,
    Structural,
}

#[derive(Default)]
pub(crate) struct SurfaceRoutingScratch {
    pub(crate) attached: Vec<Option<NodeId>>,
    pub(crate) owners: Vec<Option<NodeId>>,
    pub(crate) seen: HashSet<(usize, NodeId)>,
    pub(crate) attachment: SceneNodeAttachmentScratch,
    pub(crate) window_roots: cranpose_ui::WindowRootRoutingScratch,
    // The nodes a layout lane routing gave the surfaces, while the moved
    // lane after it is routed.
    pub(crate) laid_out: NodeMarks,
    // Each surface's count of layout lane nodes before that routing.
    pub(crate) laid_out_starts: Vec<usize>,
    pub(crate) moved: Vec<NodeId>,
}

impl SurfaceRoutingScratch {
    // Gives back the room a burst of routed nodes took.
    pub(crate) fn trim(&mut self) {
        self.attached.trim_growth_slack();
        self.owners.trim_growth_slack();
        self.moved.trim_growth_slack();
        self.seen.trim_growth_slack();
    }
}

fn append_surface_dirty_node(
    surface: &mut RootSurface<impl Renderer>,
    surface_index: usize,
    node: NodeId,
    lane: SurfaceDirtyLane,
    seen: &mut HashSet<(usize, NodeId)>,
) {
    // The scene update drops repeats of reshaped and moved nodes: the
    // reshaped ones go into a sorted partial list, the moved ones into its
    // dirty map. Both lists are taken by the frame that sees them.
    match lane {
        SurfaceDirtyLane::Layout => {
            surface.scene_dirty = true;
            surface.scoped_layout_scene_nodes.push(node);
        }
        SurfaceDirtyLane::Moved => {
            surface.scene_dirty = true;
            surface.scoped_moved_scene_nodes.push(node);
        }
        SurfaceDirtyLane::Draw => surface.scoped_draw_nodes.push(node),
        SurfaceDirtyLane::LayerProperties => surface.scoped_layer_property_nodes.push(node),
        SurfaceDirtyLane::Structural => {
            if seen.insert((surface_index, node)) {
                surface.structural_scene_nodes.push(node);
            }
        }
    }
}

// Routes `nodes` to the surfaces that show them. A lane with no nodes, as
// in most frames, returns before the routing's prologue.
#[inline]
pub(crate) fn route_nodes_by_surface<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: impl IntoIterator<Item = NodeId>,
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    let mut nodes = nodes.into_iter();
    if nodes.size_hint().1 == Some(0) {
        scratch.attached.clear();
        scratch.owners.clear();
        return;
    }
    route_batch_by_surface(app, surfaces, &mut nodes, lane, scratch);
}

#[inline(never)]
fn route_batch_by_surface<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: &mut dyn Iterator<Item = NodeId>,
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    let Some(primary_root) = app.composition.root() else {
        scratch.attached.clear();
        scratch.owners.clear();
        return;
    };
    let single_window = app.app_context.window_roots().is_empty();
    let primary = surfaces
        .iter()
        .position(|surface| surface.id == RootId::Primary);
    if single_window && let Some(index) = primary {
        let surface = &mut surfaces[index];
        if surface.scene_records == SceneRecords::Owed {
            scratch.attached.clear();
            scratch.owners.clear();
            if nodes.next().is_some() {
                surface.take_whole_scene_dirt(primary_root);
            }
            return;
        }
    }
    let mut applier = app.composition.applier_mut();
    applier.scene_nodes_attached_to_into(
        nodes,
        primary_root,
        &mut scratch.attached,
        &mut scratch.attachment,
    );
    if scratch.attached.is_empty() {
        scratch.owners.clear();
        return;
    }
    // A clear writes every control byte of the table, even of an empty one.
    if !scratch.seen.is_empty() {
        scratch.seen.clear();
    }
    if single_window {
        scratch.owners.clear();
        if let Some(index) = primary {
            let surface = &mut surfaces[index];
            for node in scratch.attached.iter().flatten().copied() {
                append_surface_dirty_node(surface, index, node, lane, &mut scratch.seen);
            }
        }
        return;
    }
    cranpose_ui::nearest_window_roots_into(
        &mut applier,
        scratch.attached.iter().flatten().copied(),
        &mut scratch.owners,
        &mut scratch.window_roots,
    );
    for (node, owner) in scratch.attached.iter().flatten().zip(&scratch.owners) {
        let node = *node;
        if let Some(index) = surfaces
            .iter()
            .position(|surface| surface.owns_nodes_under(*owner))
        {
            let surface = &mut surfaces[index];
            match surface.scene_records {
                SceneRecords::Held => {
                    append_surface_dirty_node(surface, index, node, lane, &mut scratch.seen);
                }
                SceneRecords::Owed => surface.take_whole_scene_dirt(owner.unwrap_or(primary_root)),
            }
        }
    }
}

/// Routes the nodes a layout pass laid out again, `laid_out`, and the nodes
/// it only moved. A moved node is left out when the scene update of its
/// surface lays out its placer again: that update places every child of the
/// placer's layer anew, so the node's own record would be found and settled
/// there and nowhere else.
pub(crate) fn route_geometry_scene_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    laid_out: impl IntoIterator<Item = NodeId>,
    moved: &[MovedSceneNode],
    scratch: &mut SurfaceRoutingScratch,
) {
    if moved.is_empty() {
        route_nodes_by_surface(app, surfaces, laid_out, SurfaceDirtyLane::Layout, scratch);
        return;
    }
    scratch.laid_out_starts.clear();
    scratch.laid_out_starts.extend(
        surfaces
            .iter()
            .map(|surface| surface.scoped_layout_scene_nodes.len()),
    );
    route_nodes_by_surface(app, surfaces, laid_out, SurfaceDirtyLane::Layout, scratch);
    let mut routed = std::mem::take(&mut scratch.moved);
    routed.clear();
    {
        let applier = app.composition.applier_mut();
        scratch.laid_out.reset(&applier);
        for (surface, &start) in surfaces.iter().zip(&scratch.laid_out_starts) {
            for &node in &surface.scoped_layout_scene_nodes[start..] {
                scratch.laid_out.set(&applier, node, 1);
            }
        }
        let marks = &scratch.laid_out;
        let window_roots = !app.app_context.window_roots().is_empty();
        // The children one node placed come together: their placer is
        // looked up once.
        let mut last_placer = None;
        for &moved in moved {
            let placed_again = moved.placer.is_some_and(|placer| match last_placer {
                Some((last, laid_out)) if last == placer => laid_out,
                _ => {
                    let laid_out = marks.get(&applier, placer) != 0;
                    last_placer = Some((placer, laid_out));
                    laid_out
                }
            });
            if !placed_again || window_roots && is_window_root(&applier, moved.node) {
                routed.push(moved.node);
            }
        }
    }
    route_nodes_by_surface(
        app,
        surfaces,
        routed.iter().copied(),
        SurfaceDirtyLane::Moved,
        scratch,
    );
    scratch.moved = routed;
}

/// Whether `node` is a window root, which goes to a surface of its own.
fn is_window_root(applier: &MemoryApplier, node: NodeId) -> bool {
    applier.get_ref(node).is_ok_and(|node| {
        let node: &dyn std::any::Any = node;
        node.downcast_ref::<LayoutNode>()
            .is_some_and(LayoutNode::is_window_root)
    })
}
