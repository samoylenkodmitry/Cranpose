//! Which surface each dirty node of a frame goes to.

use cranpose_core::{
    MemoryApplier, NodeId, NodeMarks, SceneNodeAttachmentScratch,
    collections::{growth_slack::GrowthSlack, map::HashSet},
};
use cranpose_render_common::{RenderScene, Renderer};
use cranpose_ui::{GeometrySceneNodes, LayoutNode};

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

impl SurfaceDirtyLane {
    // The dirty nodes of `surface` in this lane, for the caller to add to.
    fn of<R: Renderer>(self, surface: &mut RootSurface<R>) -> &mut Vec<NodeId> {
        match self {
            Self::Layout => {
                surface.scene_dirty = true;
                &mut surface.scoped_layout_scene_nodes
            }
            Self::Moved => {
                surface.scene_dirty = true;
                &mut surface.scoped_moved_scene_nodes
            }
            Self::Draw => &mut surface.scoped_draw_nodes,
            Self::LayerProperties => &mut surface.scoped_layer_property_nodes,
            Self::Structural => &mut surface.structural_scene_nodes,
        }
    }
}

#[derive(Default)]
pub(crate) struct SurfaceRoutingScratch {
    pub(crate) attached: Vec<Option<NodeId>>,
    pub(crate) owners: Vec<Option<NodeId>>,
    pub(crate) seen: HashSet<(usize, NodeId)>,
    pub(crate) attachment: SceneNodeAttachmentScratch,
    // The nodes of a routing that the scene draws no record of.
    pub(crate) undrawn: Vec<NodeId>,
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
        self.undrawn.trim_growth_slack();
        self.seen.trim_growth_slack();
    }
}

// Adds `node` to the nodes of `lane`. The scene update drops repeats of the
// other lanes: it merges the updates of a node as it keys them.
fn append_surface_dirty_node(
    surface: &mut RootSurface<impl Renderer>,
    surface_index: usize,
    node: NodeId,
    lane: SurfaceDirtyLane,
    seen: &mut HashSet<(usize, NodeId)>,
) {
    if !matches!(lane, SurfaceDirtyLane::Structural) || seen.insert((surface_index, node)) {
        lane.of(surface).push(node);
    }
}

// Routes `nodes` to the surfaces that show them. A lane with no nodes, as
// in most frames, returns before the routing's prologue.
#[inline]
pub(crate) fn route_nodes_by_surface<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: &[NodeId],
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    if nodes.is_empty() {
        scratch.attached.clear();
        scratch.owners.clear();
        return;
    }
    route_batch_by_surface(app, surfaces, nodes, lane, scratch);
}

// The index of the surface that shows the whole tree, unless a node of it is
// the root of a window.
fn sole_surface<R: Renderer>(app: &ShellApp, surfaces: &[RootSurface<R>]) -> Option<usize> {
    if !app.app_context.window_roots().is_empty() {
        return None;
    }
    surfaces
        .iter()
        .position(|surface| surface.id == RootId::Primary)
}

#[inline(never)]
fn route_batch_by_surface<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: &[NodeId],
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    scratch.attached.clear();
    scratch.owners.clear();
    let Some(primary_root) = app.composition.root() else {
        return;
    };
    // A clear writes every control byte of the table, even of an empty one.
    if !scratch.seen.is_empty() {
        scratch.seen.clear();
    }
    let sole = sole_surface(app, surfaces);
    let mut looked_for = nodes;
    if let Some(index) = sole {
        let surface = &mut surfaces[index];
        if surface.scene_records == SceneRecords::Owed {
            surface.take_whole_scene_dirt(primary_root);
            return;
        }
        // A node with a record in the scene lies in the tree, or left it
        // since the last update, which the next one finds: only the others
        // need the walk to the root.
        scratch.undrawn.clear();
        for &node in nodes {
            if surface.renderer.scene().draws(node) {
                append_surface_dirty_node(surface, index, node, lane, &mut scratch.seen);
            } else {
                scratch.undrawn.push(node);
            }
        }
        if scratch.undrawn.is_empty() {
            return;
        }
        looked_for = &scratch.undrawn;
    }
    let mut applier = app.composition.applier_mut();
    applier.scene_nodes_attached_to_into(
        looked_for.iter().copied(),
        primary_root,
        &mut scratch.attached,
        &mut scratch.attachment,
    );
    match sole {
        Some(index) => {
            let surface = &mut surfaces[index];
            for node in scratch.attached.iter().flatten().copied() {
                append_surface_dirty_node(surface, index, node, lane, &mut scratch.seen);
            }
        }
        None => route_to_owners(&mut applier, surfaces, primary_root, lane, scratch),
    }
}

// Routes the attached nodes of `scratch` to the surfaces of the windows they
// lie in.
fn route_to_owners<R: Renderer>(
    applier: &mut MemoryApplier,
    surfaces: &mut [RootSurface<R>],
    primary_root: NodeId,
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    cranpose_ui::nearest_window_roots_into(
        applier,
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

/// Routes the nodes whose layout a pass was asked for, `asked`, and those the
/// pass laid out again or only moved, `pass`, whose lists a surface may take
/// and leave empty ones for. A moved node is left out when
/// the scene update of its surface lays out its placer again: that update
/// places every child of the placer's layer anew, so the node's own record
/// would be found and settled there and nowhere else.
pub(crate) fn route_geometry_scene_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    asked: &[NodeId],
    pass: &mut GeometrySceneNodes,
    scratch: &mut SurfaceRoutingScratch,
) {
    scratch.laid_out_starts.clear();
    scratch.laid_out_starts.extend(
        surfaces
            .iter()
            .map(|surface| surface.scoped_layout_scene_nodes.len()),
    );
    route_pass_nodes(
        app,
        surfaces,
        &mut pass.reshaped,
        SurfaceDirtyLane::Layout,
        scratch,
    );
    route_nodes_by_surface(app, surfaces, asked, SurfaceDirtyLane::Layout, scratch);
    if pass.moved.is_empty() {
        return;
    }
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
        for &moved in &pass.moved {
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
    route_pass_nodes(app, surfaces, &mut routed, SurfaceDirtyLane::Moved, scratch);
    scratch.moved = routed;
}

// Routes the nodes a layout pass noted. The pass reached them from the root,
// so a surface that shows the whole tree takes the list as it is and leaves
// its empty one; the scene update drops a node that a composition after the
// pass took out.
fn route_pass_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: &mut Vec<NodeId>,
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    match sole_surface(app, surfaces).map(|index| &mut surfaces[index]) {
        Some(surface) if surface.scene_records == SceneRecords::Held && !nodes.is_empty() => {
            let waiting = lane.of(surface);
            if waiting.is_empty() {
                std::mem::swap(waiting, nodes);
            } else {
                waiting.extend_from_slice(nodes);
            }
        }
        _ => route_nodes_by_surface(app, surfaces, nodes, lane, scratch),
    }
}

/// Whether `node` is a window root, which goes to a surface of its own.
fn is_window_root(applier: &MemoryApplier, node: NodeId) -> bool {
    applier.get_ref(node).is_ok_and(|node| {
        let node: &dyn std::any::Any = node;
        node.downcast_ref::<LayoutNode>()
            .is_some_and(LayoutNode::is_window_root)
    })
}
