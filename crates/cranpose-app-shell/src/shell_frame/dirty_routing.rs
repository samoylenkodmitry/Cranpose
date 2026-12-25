//! Which surface each dirty node of a frame goes to.

use cranpose_core::{
    MemoryApplier, NodeId, NodeMarks, SceneNodeAttachmentScratch,
    collections::{growth_slack::GrowthSlack, map::HashSet},
};
use cranpose_render_common::{NodeUpdate, RenderScene, Renderer};
use cranpose_ui::{GeometrySceneNodes, LayoutNode};

use crate::{
    ShellApp,
    surface::{RootId, RootSurface, SceneRecords},
};

#[derive(Clone, Copy)]
pub(crate) enum SurfaceDirtyLane {
    Layout,
    // Another size or place alone: the children lie in the node as they lay.
    Resized,
    Moved,
    Draw,
    LayerProperties,
    Structural,
}

impl SurfaceDirtyLane {
    // Adds `nodes` to the dirty nodes of `surface` in this lane.
    fn add<R: Renderer>(
        self,
        surface: &mut RootSurface<R>,
        nodes: impl IntoIterator<Item = NodeId>,
    ) {
        let update = match self {
            Self::Layout => NodeUpdate::Content,
            Self::Resized => NodeUpdate::Resized,
            Self::Moved => NodeUpdate::Moved,
            Self::Draw => return surface.scoped_draw_nodes.extend(nodes),
            Self::LayerProperties => return surface.scoped_layer_property_nodes.extend(nodes),
            Self::Structural => return surface.structural_scene_nodes.extend(nodes),
        };
        surface.scene_dirty = true;
        surface
            .scene_updates
            .extend(nodes.into_iter().map(|node| (node, update)));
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
    // The update that a layout lane routing gave each node, while the moved
    // lane after it is routed.
    pub(crate) laid_out: NodeMarks,
    // Each surface's count of updates before that routing.
    pub(crate) laid_out_starts: Vec<usize>,
    // The nodes of a layout pass whose children the scene has to look at: a
    // child left them or lies elsewhere in them.
    pub(crate) regrouped: Vec<NodeId>,
    // The window roots' revision at the last routing of a layout pass.
    pub(crate) window_roots_seen: u64,
    pub(crate) moved: Vec<NodeId>,
}

impl SurfaceRoutingScratch {
    // Gives back the room a burst of routed nodes took.
    pub(crate) fn trim(&mut self) {
        self.attached.trim_growth_slack();
        self.owners.trim_growth_slack();
        self.moved.trim_growth_slack();
        self.regrouped.trim_growth_slack();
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
        lane.add(surface, [node]);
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

// The mark of a node that waits for `update`; a node without one has `0`.
const fn mark_of(update: NodeUpdate) -> u8 {
    update as u8 + 1
}

// Routes the nodes whose layout a pass was asked for, `asked`, and those the
// pass laid out again or only moved, `pass`. A node it reshaped goes to the
// scene with the children as they are, unless one of them left or moved. A
// moved node is left out when the scene update of its surface lays out its
// placer again: that update places every child of the placer's layer anew, so
// the node's own record would be found and settled there and nowhere else.
pub(crate) fn route_geometry_scene_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    asked: &[NodeId],
    pass: &GeometrySceneNodes,
    scratch: &mut SurfaceRoutingScratch,
) {
    scratch.laid_out_starts.clear();
    scratch
        .laid_out_starts
        .extend(surfaces.iter().map(|surface| surface.scene_updates.len()));
    if let Some(index) = sole_surface(app, surfaces) {
        surfaces[index].reserve_updates(asked.len() + pass.reshaped.len() + pass.moved.len());
    }
    route_nodes_by_surface(app, surfaces, asked, SurfaceDirtyLane::Layout, scratch);
    if !pass.unplaced.is_empty() || !pass.reshaped.is_empty() && window_roots_changed(app, scratch)
    {
        route_parted_nodes(app, surfaces, &pass.unplaced, scratch);
    }
    route_pass_nodes(
        app,
        surfaces,
        &pass.reshaped,
        SurfaceDirtyLane::Resized,
        scratch,
    );
    if pass.moved.is_empty() {
        return;
    }
    let mut routed = std::mem::take(&mut scratch.moved);
    let mut regrouped = std::mem::take(&mut scratch.regrouped);
    routed.clear();
    regrouped.clear();
    {
        let applier = app.composition.applier_mut();
        scratch.laid_out.reset(&applier);
        for (surface, &start) in surfaces.iter().zip(&scratch.laid_out_starts) {
            for &(node, update) in &surface.scene_updates[start..] {
                scratch.laid_out.set(&applier, node, mark_of(update));
            }
        }
        let window_roots = !app.app_context.window_roots().is_empty();
        for siblings in pass.moved.chunk_by(|a, b| a.placer == b.placer) {
            let nodes = siblings.iter().map(|moved| moved.node);
            let placer = siblings[0].placer;
            let mark = placer.map_or(0, |placer| scratch.laid_out.get(&applier, placer));
            if mark == mark_of(NodeUpdate::Resized) {
                regrouped.extend(placer);
            }
            if mark == 0 {
                routed.extend(nodes);
            } else if window_roots {
                routed.extend(nodes.filter(|&node| is_window_root(&applier, node)));
            }
        }
    }
    // The scene update merges the two updates of such a node.
    let lane = SurfaceDirtyLane::Layout;
    route_pass_nodes(app, surfaces, &regrouped, lane, scratch);
    route_pass_nodes(app, surfaces, &routed, SurfaceDirtyLane::Moved, scratch);
    scratch.moved = routed;
    scratch.regrouped = regrouped;
}

// Whether a node became a window root, or ceased to be one, since the last
// routing that asked.
#[inline]
fn window_roots_changed(app: &ShellApp, scratch: &mut SurfaceRoutingScratch) -> bool {
    let revision = app.app_context.window_roots().revision();
    std::mem::replace(&mut scratch.window_roots_seen, revision) != revision
}

// Routes the node each scene draws an unplaced node or a window root within:
// drawn again, it drops what it drew for that node. Out of line: a pass
// rarely unplaces nodes, and few make a node a window root.
#[inline(never)]
fn route_parted_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    unplaced: &[NodeId],
    scratch: &mut SurfaceRoutingScratch,
) {
    let mut parted = std::mem::take(&mut scratch.regrouped);
    parted.clear();
    let window_roots = app.app_context.window_roots().entries();
    let left = unplaced.iter().copied();
    for node in left.chain(window_roots.iter().map(|root| root.node)) {
        parted.extend(
            surfaces
                .iter()
                .filter_map(|surface| surface.renderer.scene().drawn_parent(node)),
        );
    }
    route_pass_nodes(app, surfaces, &parted, SurfaceDirtyLane::Layout, scratch);
    scratch.regrouped = parted;
}

// Routes the nodes a layout pass noted. The pass reached them from the root,
// so a surface that shows the whole tree takes them as they are; the scene
// update drops one that a composition after it took out.
fn route_pass_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    nodes: &[NodeId],
    lane: SurfaceDirtyLane,
    scratch: &mut SurfaceRoutingScratch,
) {
    match sole_surface(app, surfaces).map(|index| &mut surfaces[index]) {
        Some(surface) if surface.scene_records == SceneRecords::Held && !nodes.is_empty() => {
            lane.add(surface, nodes.iter().copied());
        }
        _ => route_nodes_by_surface(app, surfaces, nodes, lane, scratch),
    }
}

fn is_window_root(applier: &MemoryApplier, node: NodeId) -> bool {
    applier.get_ref(node).is_ok_and(|node| {
        let node: &dyn std::any::Any = node;
        node.downcast_ref::<LayoutNode>()
            .is_some_and(LayoutNode::is_window_root)
    })
}
