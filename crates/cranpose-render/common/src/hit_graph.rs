use std::rc::Rc;

use cranpose_core::{NodeId, RecordId};
use cranpose_ui_graphics::{Point, Rect, RoundedCornerShape, layer_transform::layer_surface};

use crate::{
    graph::{HitTestNode, ProjectiveTransform, quad_bounds},
    graph_scene::{
        HitClip, HitGeometry, HitRegion, HitTargetSpec, HitTargets, RenderDiagnostics, Scene,
        SurfaceGeometry, SurfaceTarget,
    },
    primitive_emit::resolve_clip,
    scene_pick::{ScenePick, SurfaceHolds},
    scene_store::{LayerRef, SceneStore},
};

/// Receives the hit targets that `collect_hits_from_graph` finds in a scene.
pub trait HitGraphSink {
    /// Records an interactive node. `capture_path` lists the node first and then its pointer-input
    /// ancestors from the nearest outward, and `geometry` is in window space.
    fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        hit: &HitTestNode,
    );

    /// Where the gestures on mesh surfaces keep the meshes they hold from
    /// one collection of the targets to the next; `None` for a sink that
    /// sends no gestures, where each scene's pick keeps its own.
    fn surface_holds(&self) -> Option<&SurfaceHolds> {
        None
    }
}

impl HitGraphSink for Scene {
    fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        hit: &HitTestNode,
    ) {
        Self::push_hit(self, node_id, capture_path, geometry, hit_spec(hit));
    }

    fn surface_holds(&self) -> Option<&SurfaceHolds> {
        Some(&self.holds)
    }
}

impl HitGraphSink for HitTargets<'_> {
    fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        hit: &HitTestNode,
    ) {
        self.push(node_id, capture_path, geometry, hit_spec(hit));
    }

    fn surface_holds(&self) -> Option<&SurfaceHolds> {
        Some(self.holds)
    }
}

struct SingleHit<'a> {
    hit: Option<HitRegion>,
    diagnostics: &'a Rc<RenderDiagnostics>,
    holds: &'a SurfaceHolds,
}

impl HitGraphSink for SingleHit<'_> {
    fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        hit: &HitTestNode,
    ) {
        self.hit = HitRegion::from_spec(
            node_id,
            capture_path,
            geometry,
            hit_spec(hit),
            self.diagnostics,
        );
    }

    fn surface_holds(&self) -> Option<&SurfaceHolds> {
        Some(self.holds)
    }
}

fn hit_spec(hit: &HitTestNode) -> HitTargetSpec<'_> {
    HitTargetSpec {
        shape: None,
        handlers: &hit.handlers,
    }
}

/// Walks `layer` and the layers beneath it in draw order and pushes to `sink` a hit target for
/// each node that has a hit test, with its geometry in window space. `parent_transform` maps
/// the parent layer's space to the window, and `parent_hit_clip` is the clip bounds that the
/// layers above impose.
pub fn collect_hits_from_graph<S: HitGraphSink>(
    layer: LayerRef<'_>,
    parent_transform: ProjectiveTransform,
    sink: &mut S,
    parent_hit_clip: Option<Rect>,
) {
    if !layer.has_hit_targets() {
        return;
    }
    let mut walk =
        crate::thread_state::with(|state| state.hit_walk_scratch.take()).unwrap_or_default();
    walk.collect(layer, parent_transform, sink, parent_hit_clip);
    walk.trim();
    crate::thread_state::with(|state| state.hit_walk_scratch.set(Some(walk)));
}

const INLINE_CAPTURE_PATH: usize = 8;

fn fill_capture_path<'a>(
    node_id: NodeId,
    ancestors: &[NodeId],
    inline: &'a mut [NodeId; INLINE_CAPTURE_PATH],
    spill: &'a mut Vec<NodeId>,
) -> &'a [NodeId] {
    let len = 1 + ancestors.len();
    if len <= INLINE_CAPTURE_PATH {
        for (slot, &ancestor) in inline[1..len].iter_mut().zip(ancestors.iter().rev()) {
            *slot = ancestor;
        }
        return &inline[..len];
    }
    fill_capture_path_spill(node_id, ancestors, spill)
}

#[cold]
#[inline(never)]
fn fill_capture_path_spill<'a>(
    node_id: NodeId,
    ancestors: &[NodeId],
    spill: &'a mut Vec<NodeId>,
) -> &'a [NodeId] {
    spill.clear();
    spill.reserve(1 + ancestors.len());
    spill.push(node_id);
    spill.extend(ancestors.iter().rev().copied());
    spill.as_slice()
}

// Reusable scratch buffers for hit-graph walks so `Scene` queries allocate
// nothing after warm-up while keeping `EnteredLayer` small and `Copy`.
#[derive(Default)]
pub(crate) struct HitWalk {
    hit_clips: Vec<HitClip>,
    pointer_input_ancestors: Vec<NodeId>,
    capture_path: Vec<NodeId>,
    saved_surfaces: Vec<Option<SurfaceWalk>>,
    surface_clips: Vec<HitClip>,
    chain: Vec<RecordId>,
}

struct Walk<'w> {
    buf: &'w mut HitWalk,
    holds: Option<SurfaceHolds>,
    surface: Option<SurfaceWalk>,
    scrollable_depth: usize,
    placed: PlacedNode,
}

fn drop_if_over<T>(buf: &mut Vec<T>, max: usize) {
    if buf.capacity() > max {
        *buf = Vec::new();
    }
}

#[derive(Clone, Copy)]
struct SurfaceExit {
    entered: bool,
    content_clip: bool,
}

impl SurfaceExit {
    const NONE: Self = Self {
        entered: false,
        content_clip: false,
    };

    fn active(self) -> bool {
        self.entered || self.content_clip
    }
}

struct LayerAncestor {
    pointer_input: bool,
    scrollable: bool,
}

struct SurfaceWalk {
    target: Rc<SurfaceTarget>,
    clips_start: usize,
}

#[derive(Default)]
struct ParentSpace {
    scene: Option<Rc<ScenePick>>,
    scene_clips: (Option<Rect>, usize),
    content: Option<ProjectiveTransform>,
    content_clip: Option<Rect>,
    behind_doorway: bool,
    unseen: bool,
}

impl HitWalk {
    pub(crate) fn collect<S: HitGraphSink>(
        &mut self,
        layer: LayerRef<'_>,
        parent_transform: ProjectiveTransform,
        sink: &mut S,
        parent_hit_clip: Option<Rect>,
    ) {
        if !layer.has_hit_targets() {
            return;
        }
        self.clear();
        let mut walk = Walk::new(self, sink.surface_holds().cloned());
        walk.visit(
            sink,
            layer,
            &parent_transform,
            parent_hit_clip,
            &ParentSpace::default(),
        );
        self.clear();
    }

    // Resolves one node's hit target along its ancestor chain without
    // collecting the rest of the scene.
    pub(crate) fn find_target(
        &mut self,
        store: &SceneStore,
        root: LayerRef<'_>,
        target: RecordId,
        holds: &SurfaceHolds,
        diagnostics: &Rc<RenderDiagnostics>,
    ) -> Option<HitRegion> {
        let target_layer = store.layer(target);
        let node_id = target_layer.node_id()?;
        let hit = target_layer.hit_test()?;
        if (hit.handlers.pointer_inputs().is_empty() && hit.handlers.pointer_icon().is_none())
            || !root.has_hit_targets()
        {
            return None;
        }
        self.clear();
        let mut sink = SingleHit {
            hit: None,
            diagnostics,
            holds,
        };
        let mut walk = Walk::new(self, Some(holds.clone()));
        let found = walk.find_along_chain(store, root, (target_layer, node_id, hit), &mut sink);
        self.clear();
        found
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn trim(&mut self) {
        const MAX_DEPTH: usize = 32;
        const MAX_SURFACES: usize = 4;
        drop_if_over(&mut self.hit_clips, MAX_DEPTH);
        drop_if_over(&mut self.pointer_input_ancestors, MAX_DEPTH);
        drop_if_over(&mut self.capture_path, MAX_DEPTH);
        drop_if_over(&mut self.chain, MAX_DEPTH);
        drop_if_over(&mut self.saved_surfaces, MAX_SURFACES);
        drop_if_over(&mut self.surface_clips, MAX_SURFACES);
    }

    #[inline(never)]
    fn clear(&mut self) {
        self.saved_surfaces.clear();
        self.surface_clips.clear();
        self.hit_clips.clear();
        self.pointer_input_ancestors.clear();
        self.capture_path.clear();
        self.chain.clear();
    }
}

impl<'w> Walk<'w> {
    fn new(buf: &'w mut HitWalk, holds: Option<SurfaceHolds>) -> Self {
        Self {
            buf,
            holds,
            surface: None,
            scrollable_depth: 0,
            placed: PlacedNode::empty(),
        }
    }

    fn find_along_chain(
        &mut self,
        store: &SceneStore,
        root: LayerRef<'_>,
        (target, node_id, hit): (LayerRef<'_>, NodeId, &HitTestNode),
        sink: &mut SingleHit<'_>,
    ) -> Option<HitRegion> {
        let mut current = Some(target);
        while let Some(layer) = current {
            let id = layer.id();
            self.buf.chain.push(id);
            if id == root.id() {
                break;
            }
            current = layer.parent();
        }
        if self.buf.chain.last().is_none_or(|&top| top != root.id()) {
            return None;
        }
        let mut transform = ProjectiveTransform::identity();
        let mut hit_clip = None;
        let mut space = ParentSpace::default();
        for index in (0..self.buf.chain.len()).rev() {
            let layer = store.layer(self.buf.chain[index]);
            let step = self.enter_layer(layer, &transform, hit_clip, &space)?;
            if index == 0 {
                if !self.hides_targets(step.unseen, step.behind_doorway) {
                    self.push_node(sink, node_id, hit);
                }
                return sink.hit.take();
            }
            let _ = self.push_ancestor(layer);
            if self.needs_child_space(layer, &step, &space) {
                space = self.child_space(layer, &step, &space);
            }
            transform = step.transform;
            hit_clip = step.hit_clip_bounds;
        }
        None
    }

    fn enter_layer(
        &mut self,
        layer: LayerRef<'_>,
        parent_transform: &ProjectiveTransform,
        parent_hit_clip: Option<Rect>,
        space: &ParentSpace,
    ) -> Option<EnteredLayer> {
        if !layer.has_hit_targets() {
            return None;
        }
        let in_scene = space.scene.is_some();
        let (doorway, unseen) = if in_scene {
            Self::seen(layer, space)?
        } else {
            (false, space.unseen)
        };
        let transform = layer.transform_to_parent().then(*parent_transform);
        // The node's handlers sit on its own rect; its clip, at its layer's
        // bounds, cuts them as it cuts what the layer holds.
        let node_rect = layer.node_rect();
        let transformed_quad = hit_quad(&transform, node_rect);
        let transformed_rect = quad_bounds(transformed_quad);

        // Inside a scene the camera's pick decides where the surfaces'
        // content takes input, whatever their flat stand-ins show: an eye
        // behind a wall still sees what lies through its doorway.
        if !in_scene && (transformed_rect.width <= 0.0 || transformed_rect.height <= 0.0) {
            return None;
        }
        let world_to_local = match transform.inverse() {
            Some(inverse) => inverse,
            None if in_scene => ProjectiveTransform::identity(),
            None => return None,
        };

        let (surface_exit, content, content_clip_bounds) =
            if doorway || in_scene || space.content.is_some() {
                self.enter_content(layer, (space, doorway))
            } else {
                (SurfaceExit::NONE, None, space.content_clip)
            };
        let behind_doorway = space.behind_doorway || doorway;
        let Some((hit_clip_bounds, pushed_clip)) =
            self.push_window_clip(layer, &transform, (parent_hit_clip, in_scene))
        else {
            if surface_exit.active() {
                self.leave(surface_exit);
            }
            return None;
        };

        self.placed = PlacedNode {
            rect: transformed_rect,
            quad: transformed_quad,
            local_bounds: node_rect,
            world_to_local,
            hit_clip_bounds,
            content,
            content_clip: content_clip_bounds,
        };
        Some(EnteredLayer {
            transform,
            hit_clip_bounds,
            pushed_clip,
            surface_exit,
            behind_doorway,
            unseen,
        })
    }

    fn visit<S: HitGraphSink>(
        &mut self,
        sink: &mut S,
        layer: LayerRef<'_>,
        parent_transform: &ProjectiveTransform,
        parent_hit_clip: Option<Rect>,
        space: &ParentSpace,
    ) {
        let Some(step) = self.enter_layer(layer, parent_transform, parent_hit_clip, space) else {
            return;
        };

        if let (Some(node_id), Some(hit), false) = (
            layer.node_id(),
            layer.hit_test(),
            self.hides_targets(step.unseen, step.behind_doorway),
        ) {
            self.push_node(sink, node_id, hit);
        }

        let mut children = layer.children();
        if let Some(first_child) = children.next() {
            let ancestor = self.push_ancestor(layer);
            let next_space = if self.needs_child_space(layer, &step, space) {
                Some(self.child_space(layer, &step, space))
            } else {
                None
            };
            let child_space = next_space.as_ref().unwrap_or(space);
            let mut next = Some(first_child);
            while let Some(child_layer) = next {
                self.visit(
                    sink,
                    child_layer,
                    &step.transform,
                    step.hit_clip_bounds,
                    child_space,
                );
                next = children.next();
            }
            if ancestor.scrollable {
                self.scrollable_depth -= 1;
            }
            if ancestor.pointer_input {
                let _: Option<NodeId> = self.buf.pointer_input_ancestors.pop();
            }
        }

        if step.pushed_clip {
            let _ = self.buf.hit_clips.pop();
        }
        if step.surface_exit.active() {
            self.leave(step.surface_exit);
        }
    }

    fn push_ancestor(&mut self, layer: LayerRef<'_>) -> LayerAncestor {
        let mut pushed = LayerAncestor {
            pointer_input: false,
            scrollable: false,
        };
        if let Some(hit) = layer.hit_test() {
            if !hit.handlers.pointer_inputs().is_empty()
                && let Some(node_id) = layer.node_id()
            {
                self.buf.pointer_input_ancestors.push(node_id);
                pushed.pointer_input = true;
            }
            if hit.handlers.scrollable_container() {
                self.scrollable_depth += 1;
                pushed.scrollable = true;
            }
        }
        pushed
    }

    fn needs_child_space(
        &self,
        layer: LayerRef<'_>,
        step: &EnteredLayer,
        space: &ParentSpace,
    ) -> bool {
        space.scene.is_some()
            || self.placed.content.is_some()
            || step.behind_doorway
            || step.unseen
            || crate::space::scene_of(layer).is_some()
    }

    fn push_node<S: HitGraphSink>(&mut self, sink: &mut S, node_id: NodeId, hit: &HitTestNode) {
        let mut inline = [node_id; INLINE_CAPTURE_PATH];
        let capture_path = fill_capture_path(
            node_id,
            &self.buf.pointer_input_ancestors,
            &mut inline,
            &mut self.buf.capture_path,
        );
        let node = &self.placed;
        let content_to_local = node.content.and_then(ProjectiveTransform::inverse);
        let surface =
            self.surface
                .as_ref()
                .zip(content_to_local)
                .map(|(surface, content_to_local)| SurfaceGeometry {
                    target: &surface.target,
                    content_to_local,
                    clip_bounds: node.content_clip,
                    clips: &self.buf.surface_clips[surface.clips_start..],
                });
        sink.push_hit(
            node_id,
            capture_path,
            HitGeometry {
                rect: node.rect,
                quad: node.quad,
                local_bounds: node.local_bounds,
                world_to_local: node.world_to_local,
                hit_clip_bounds: node.hit_clip_bounds,
                hit_clips: &self.buf.hit_clips,
                surface,
                in_scrollable_container: self.scrollable_depth > 0
                    || hit.handlers.scrollable_container(),
            },
            hit,
        );
    }

    // Out of line so 2D traversals keep the hot hit loop compact and share one 3D pick path.
    #[cold]
    #[inline(never)]
    fn child_space(
        &self,
        layer: LayerRef<'_>,
        step: &EnteredLayer,
        space: &ParentSpace,
    ) -> ParentSpace {
        let through_portal = space
            .scene
            .as_ref()
            .is_some_and(|scene| scene.holds_scene(layer));
        let shown = if layer.wraps().is_none()
            && !through_portal
            && crate::space::scene_of(layer).is_some()
            && !step.hit_clip_bounds.is_some_and(|clip| {
                step.transform
                    .bounds_for_rect(layer.local_bounds())
                    .intersect(clip)
                    .is_none()
            }) {
            ScenePick::of(layer, step.transform, self.holds.as_ref()).map(Rc::new)
        } else {
            None
        };
        let (scene, scene_clips) = match shown {
            Some(pick) => (Some(pick), (step.hit_clip_bounds, self.buf.hit_clips.len())),
            None => (space.scene.clone(), space.scene_clips),
        };
        ParentSpace {
            scene,
            scene_clips,
            content: self.placed.content,
            content_clip: self.placed.content_clip,
            behind_doorway: step.behind_doorway,
            unseen: step.unseen,
        }
    }

    fn enter_surface(&mut self, layer: LayerRef<'_>, space: &ParentSpace) -> bool {
        let Some(pick) = space.scene.as_ref() else {
            return false;
        };
        let Some(index) = pick.index_of(layer) else {
            return false;
        };
        let (outer_clip_bounds, outer_clip_count) = space.scene_clips;
        let target = Rc::new(SurfaceTarget {
            pick: Rc::clone(pick),
            index,
            outer_clip_bounds,
            outer_clips: self.buf.hit_clips[..outer_clip_count.min(self.buf.hit_clips.len())]
                .to_vec(),
        });
        let previous = self.surface.replace(SurfaceWalk {
            target,
            clips_start: self.buf.surface_clips.len(),
        });
        self.buf.saved_surfaces.push(previous);
        true
    }

    fn doorway(layer: LayerRef<'_>, space: &ParentSpace) -> Option<bool> {
        let Some(pick) = space.scene.as_ref().filter(|pick| pick.holds_scene(layer)) else {
            return Some(false);
        };
        pick.sees_scene(layer).then_some(true)
    }

    #[cold]
    #[inline(never)]
    fn seen(layer: LayerRef<'_>, space: &ParentSpace) -> Option<(bool, bool)> {
        let doorway = Self::doorway(layer, space)?;
        let unseen = !doorway && (space.unseen || Self::unseen_surface(layer, space));
        Some((doorway, unseen))
    }

    fn hides_targets(&self, unseen: bool, behind_doorway: bool) -> bool {
        unseen || (behind_doorway && self.surface.is_none())
    }

    fn unseen_surface(layer: LayerRef<'_>, space: &ParentSpace) -> bool {
        space.scene.as_ref().is_some_and(|pick| {
            layer_surface(layer.graphics_layer()).is_some() && pick.index_of(layer).is_none()
        })
    }

    #[cold]
    #[inline(never)]
    fn enter_content(
        &mut self,
        layer: LayerRef<'_>,
        (space, doorway): (&ParentSpace, bool),
    ) -> (SurfaceExit, Option<ProjectiveTransform>, Option<Rect>) {
        if doorway {
            self.buf.saved_surfaces.push(self.surface.take());
            return (
                SurfaceExit {
                    entered: true,
                    content_clip: false,
                },
                None,
                None,
            );
        }
        let entered = self.enter_surface(layer, space);
        // A surface's content starts a space of its own, which the clips of
        // the content above do not cut.
        let (content, above) = if entered {
            (Some(ProjectiveTransform::identity()), None)
        } else {
            (
                space
                    .content
                    .map(|parent| layer.transform_to_parent().then(parent)),
                space.content_clip,
            )
        };
        let content_clip = self.push_content_clip(layer, content, above);
        (
            SurfaceExit {
                entered,
                content_clip: content_clip.pushed,
            },
            content,
            content_clip.bounds,
        )
    }

    fn push_window_clip(
        &mut self,
        layer: LayerRef<'_>,
        transform: &ProjectiveTransform,
        (parent_hit_clip, in_scene): (Option<Rect>, bool),
    ) -> Option<(Option<Rect>, bool)> {
        let Some(local_clip) = layer.clip_rect().filter(|_| !in_scene) else {
            return Some((parent_hit_clip, false));
        };
        self.push_window_clip_rect(local_clip, transform, parent_hit_clip)
    }

    #[inline(never)]
    fn push_window_clip_rect(
        &mut self,
        local_clip: Rect,
        transform: &ProjectiveTransform,
        parent_hit_clip: Option<Rect>,
    ) -> Option<(Option<Rect>, bool)> {
        let quad = hit_quad(transform, local_clip);
        let bounds = quad_bounds(quad);
        let resolved = resolve_clip(parent_hit_clip, Some(bounds));
        if resolved.is_some_and(|clip| clip.is_empty()) {
            return None;
        }
        self.buf.hit_clips.push(HitClip { quad, bounds });
        Some((resolved, true))
    }

    fn push_content_clip(
        &mut self,
        layer: LayerRef<'_>,
        content: Option<ProjectiveTransform>,
        parent_clip: Option<Rect>,
    ) -> ContentClip {
        let unclipped = ContentClip {
            bounds: parent_clip,
            pushed: false,
        };
        let (Some(_), Some(content)) = (self.surface.as_ref(), content) else {
            return unclipped;
        };
        let Some(local_clip) = layer.clip_rect() else {
            return unclipped;
        };
        let quad = hit_quad(&content, local_clip);
        let bounds = quad_bounds(quad);
        self.buf.surface_clips.push(HitClip { quad, bounds });
        ContentClip {
            bounds: resolve_clip(parent_clip, Some(bounds)),
            pushed: true,
        }
    }

    #[cold]
    #[inline(never)]
    fn leave(&mut self, exit: SurfaceExit) {
        if exit.content_clip {
            let _ = self.buf.surface_clips.pop();
        }
        if exit.entered
            && let Some(previous) = self.buf.saved_surfaces.pop()
        {
            self.surface = previous;
        }
    }
}

#[derive(Clone, Copy)]
struct EnteredLayer {
    transform: ProjectiveTransform,
    hit_clip_bounds: Option<Rect>,
    pushed_clip: bool,
    surface_exit: SurfaceExit,
    behind_doorway: bool,
    unseen: bool,
}

#[derive(Clone, Copy)]
struct PlacedNode {
    rect: Rect,
    quad: [[f32; 2]; 4],
    local_bounds: Rect,
    world_to_local: ProjectiveTransform,
    hit_clip_bounds: Option<Rect>,
    content: Option<ProjectiveTransform>,
    content_clip: Option<Rect>,
}

impl PlacedNode {
    fn empty() -> Self {
        let zero = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        Self {
            rect: zero,
            quad: [[0.0; 2]; 4],
            local_bounds: zero,
            world_to_local: ProjectiveTransform::identity(),
            hit_clip_bounds: None,
            content: None,
            content_clip: None,
        }
    }
}

struct ContentClip {
    bounds: Option<Rect>,
    pushed: bool,
}

fn hit_quad(transform: &ProjectiveTransform, rect: Rect) -> [[f32; 2]; 4] {
    if transform.rect_in_front(rect) {
        return transform.map_rect(rect);
    }
    hit_quad_behind(transform, rect)
}

#[cold]
#[inline(never)]
fn hit_quad_behind(transform: &ProjectiveTransform, rect: Rect) -> [[f32; 2]; 4] {
    let bounds = transform.bounds_for_rect(rect);
    let (right, bottom) = (bounds.x + bounds.width, bounds.y + bounds.height);
    [
        [bounds.x, bounds.y],
        [right, bounds.y],
        [bounds.x, bottom],
        [right, bottom],
    ]
}

pub(crate) fn point_in_rounded_rect(point: Point, rect: Rect, shape: RoundedCornerShape) -> bool {
    if !rect.contains(point.x, point.y) {
        return false;
    }

    let local_x = point.x - rect.x;
    let local_y = point.y - rect.y;
    let radii = shape.resolve(rect.width, rect.height);
    let tl = radii.top_left;
    let tr = radii.top_right;
    let bl = radii.bottom_left;
    let br = radii.bottom_right;

    if local_x < tl && local_y < tl {
        let dx = tl - local_x;
        let dy = tl - local_y;
        return dx * dx + dy * dy <= tl * tl;
    }

    if local_x > rect.width - tr && local_y < tr {
        let dx = local_x - (rect.width - tr);
        let dy = tr - local_y;
        return dx * dx + dy * dy <= tr * tr;
    }

    if local_x < bl && local_y > rect.height - bl {
        let dx = bl - local_x;
        let dy = local_y - (rect.height - bl);
        return dx * dx + dy * dy <= bl * bl;
    }

    if local_x > rect.width - br && local_y > rect.height - br {
        let dx = local_x - (rect.width - br);
        let dy = local_y - (rect.height - br);
        return dx * dx + dy * dy <= br * br;
    }

    true
}

pub(crate) fn point_in_quad(point: Point, quad: [[f32; 2]; 4]) -> bool {
    point_in_triangle(point, quad[0], quad[1], quad[3])
        || point_in_triangle(point, quad[0], quad[3], quad[2])
}

fn point_in_triangle(point: Point, a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let d1 = triangle_sign(point, a, b);
    let d2 = triangle_sign(point, b, c);
    let d3 = triangle_sign(point, c, a);
    let has_negative = d1 < -f32::EPSILON || d2 < -f32::EPSILON || d3 < -f32::EPSILON;
    let has_positive = d1 > f32::EPSILON || d2 > f32::EPSILON || d3 > f32::EPSILON;
    !(has_negative && has_positive)
}

fn triangle_sign(point: Point, a: [f32; 2], b: [f32; 2]) -> f32 {
    (point.x - b[0]) * (a[1] - b[1]) - (a[0] - b[0]) * (point.y - b[1])
}

#[cfg(test)]
#[path = "tests/hit_graph_tests.rs"]
mod tests;
