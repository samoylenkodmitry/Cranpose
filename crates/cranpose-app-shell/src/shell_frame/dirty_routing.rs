//! Which surface each dirty node of a frame goes to.

use cranpose_core::{
    MemoryApplier, NodeId, NodeMarks, SceneNodeAttachmentScratch,
    collections::{growth_slack::GrowthSlack, map::HashSet},
};
use cranpose_render_common::{NodeUpdate, RenderScene, Renderer};
use cranpose_ui::{GeometrySceneNodes, MovedSceneNode};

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
    // The nodes of a routing that the scene draws, and those that it draws no
    // record of.
    pub(crate) drawn: Vec<NodeId>,
    pub(crate) undrawn: Vec<NodeId>,
    pub(crate) window_roots: cranpose_ui::WindowRootRoutingScratch,
    // The placers of the nodes that a layout pass moved, while those nodes are
    // routed.
    pub(crate) placers: NodeMarks,
    // Each surface's count of updates before the routing of a layout pass.
    pub(crate) laid_out_starts: Vec<usize>,
    // The nodes that a child left in a layout pass.
    pub(crate) parted: Vec<NodeId>,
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
        self.parted.trim_growth_slack();
        self.drawn.trim_growth_slack();
        self.undrawn.trim_growth_slack();
        self.seen.trim_growth_slack();
    }
}

// Adds `nodes` to the nodes of `lane`. The scene update drops repeats of the
// other lanes: it merges the updates of a node as it keys them.
fn append_surface_dirty_nodes(
    surface: &mut RootSurface<impl Renderer>,
    surface_index: usize,
    nodes: impl IntoIterator<Item = NodeId>,
    lane: SurfaceDirtyLane,
    seen: &mut HashSet<(usize, NodeId)>,
) {
    let nodes = nodes.into_iter();
    if matches!(lane, SurfaceDirtyLane::Structural) {
        lane.add(
            surface,
            nodes.filter(|node| seen.insert((surface_index, *node))),
        );
    } else {
        lane.add(surface, nodes);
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
        scratch.drawn.clear();
        scratch.undrawn.clear();
        let scene = surface.renderer.scene();
        for &node in nodes {
            let found = if scene.draws(node) {
                &mut scratch.drawn
            } else {
                &mut scratch.undrawn
            };
            found.push(node);
        }
        let drawn = scratch.drawn.iter().copied();
        append_surface_dirty_nodes(surface, index, drawn, lane, &mut scratch.seen);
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
            let attached = scratch.attached.iter().flatten().copied();
            let surface = &mut surfaces[index];
            append_surface_dirty_nodes(surface, index, attached, lane, &mut scratch.seen);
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
                    append_surface_dirty_nodes(surface, index, [node], lane, &mut scratch.seen);
                }
                SceneRecords::Owed => surface.take_whole_scene_dirt(owner.unwrap_or(primary_root)),
            }
        }
    }
}

// The marks of a node that placed a moved node, and of one that a surface
// lays out again too; any other node has `0`.
const MOVED_CHILDREN: u8 = 1;
const LAID_OUT: u8 = 2;

// Routes the nodes whose layout a pass was asked for, `asked`, and those the
// pass laid out again or only moved, `pass`. A node it reshaped goes to the
// scene with the children as they are, unless one of them left or moved. The
// surface of a window root draws it at the origin wherever its placer puts it.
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
    if !pass.moved.is_empty() {
        route_moved_nodes(app, surfaces, &pass.moved, scratch);
    }
}

// Routes the nodes `moved` in their placers after the other nodes of their
// layout pass. A placer that an update of the pass lays out again takes its
// children with it: that update places every child of the placer's layer anew,
// so the child's own record would be found and settled there and nowhere else.
#[inline]
fn route_moved_nodes<R: Renderer>(
    app: &mut ShellApp,
    surfaces: &mut [RootSurface<R>],
    moved: &[MovedSceneNode],
    scratch: &mut SurfaceRoutingScratch,
) {
    let siblings = || moved.chunk_by(|a, b| a.placer == b.placer);
    let applier = app.composition.applier_mut();
    let marks = &mut scratch.placers;
    marks.reset(&applier);
    // The groups of siblings whose placer no update lays out again.
    let mut apart = 0;
    for group in siblings() {
        apart += 1;
        if let Some(placer) = group[0].placer {
            marks.set(&applier, placer, MOVED_CHILDREN);
        }
    }
    for (surface, &start) in surfaces.iter_mut().zip(&scratch.laid_out_starts) {
        for (node, update) in &mut surface.scene_updates[start..] {
            let mark = marks.get(&applier, *node);
            if mark != 0 {
                *update = NodeUpdate::Content;
            }
            if mark == MOVED_CHILDREN {
                marks.set(&applier, *node, LAID_OUT);
                apart -= 1;
            }
        }
    }
    if apart == 0 {
        return;
    }
    let mut routed = std::mem::take(&mut scratch.moved);
    routed.clear();
    for group in siblings() {
        let placer = group[0].placer;
        if placer.is_none_or(|placer| marks.get(&applier, placer) != LAID_OUT) {
            routed.extend(group.iter().map(|moved| moved.node));
        }
    }
    drop(applier);
    route_pass_nodes(app, surfaces, &routed, SurfaceDirtyLane::Moved, scratch);
    scratch.moved = routed;
}

// Whether a node became a window root, or ceased to be one, since the last
// routing that asked.
#[inline]
fn window_roots_changed(app: &ShellApp, scratch: &SurfaceRoutingScratch) -> bool {
    app.app_context.window_roots().revision() != scratch.window_roots_seen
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
    let mut parted = std::mem::take(&mut scratch.parted);
    parted.clear();
    let mut part = |node| {
        parted.extend(
            surfaces
                .iter()
                .filter_map(|surface| surface.renderer.scene().drawn_parent(node)),
        );
    };
    unplaced.iter().copied().for_each(&mut part);
    if window_roots_changed(app, scratch) {
        let window_roots = app.app_context.window_roots();
        scratch.window_roots_seen = window_roots.revision();
        window_roots
            .entries()
            .iter()
            .for_each(|root| part(root.node));
    }
    route_pass_nodes(app, surfaces, &parted, SurfaceDirtyLane::Layout, scratch);
    scratch.parted = parted;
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
