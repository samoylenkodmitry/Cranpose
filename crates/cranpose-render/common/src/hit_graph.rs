use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{Point, Rect, RoundedCornerShape, layer_transform::layer_surface};
use smallvec::SmallVec;

use crate::{
    graph::{HitTestNode, ProjectiveTransform, quad_bounds},
    graph_scene::{
        HitClip, HitGeometry, HitRegion, HitTargetSpec, HitTargets, RenderDiagnostics, Scene,
        SurfaceGeometry, SurfaceTarget,
    },
    primitive_emit::resolve_clip,
    scene_pick::{ScenePick, SurfaceHolds},
    scene_store::LayerRef,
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
    let holds = sink.surface_holds().cloned();
    let mut walk = HitWalk {
        sink,
        holds,
        hit_clips: Vec::new(),
        pointer_input_ancestors: Vec::new(),
        capture_path: SmallVec::new(),
        surface: None,
        scrollable_depth: 0,
    };
    walk.visit(
        layer,
        parent_transform,
        parent_hit_clip,
        &ParentSpace::default(),
    );
}

// Resolves one node's hit target along its ancestor chain without collecting
// the rest of the scene.
pub(crate) fn find_hit_target_in_graph(
    root: LayerRef<'_>,
    target: LayerRef<'_>,
    holds: &SurfaceHolds,
    diagnostics: &Rc<RenderDiagnostics>,
) -> Option<HitRegion> {
    let node_id = target.node_id()?;
    let hit = target.hit_test()?;
    if (hit.handlers.pointer_inputs().is_empty() && hit.handlers.pointer_icon().is_none())
        || !root.has_hit_targets()
    {
        return None;
    }
    let mut chain: SmallVec<[LayerRef<'_>; 16]> = SmallVec::new();
    let mut current = Some(target);
    while let Some(layer) = current {
        chain.push(layer);
        if layer.id() == root.id() {
            break;
        }
        current = layer.parent();
    }
    if chain.last().is_none_or(|top| top.id() != root.id()) {
        return None;
    }
    let mut sink = SingleHit {
        hit: None,
        diagnostics,
        holds,
    };
    let mut walk = HitWalk {
        sink: &mut sink,
        holds: Some(holds.clone()),
        hit_clips: Vec::new(),
        pointer_input_ancestors: Vec::new(),
        capture_path: SmallVec::new(),
        surface: None,
        scrollable_depth: 0,
    };
    let mut transform = ProjectiveTransform::identity();
    let mut hit_clip = None;
    let mut space = ParentSpace::default();
    for (index, layer) in chain.iter().copied().rev().enumerate() {
        let step = walk.enter_layer(layer, transform, hit_clip, &space)?;
        if index + 1 == chain.len() {
            if !walk.hides_targets(step.unseen, step.behind_doorway) {
                walk.push_node(node_id, hit, step.placed);
            }
            return sink.hit;
        }
        if let Some(ancestor) = layer.hit_test() {
            if !ancestor.handlers.pointer_inputs().is_empty()
                && let Some(ancestor_id) = layer.node_id()
            {
                walk.pointer_input_ancestors.push(ancestor_id);
            }
            if ancestor.handlers.scrollable_container() {
                walk.scrollable_depth += 1;
            }
        }
        space = ParentSpace {
            content: step.placed.content,
            content_clip: step.placed.content_clip,
            behind_doorway: step.behind_doorway,
            unseen: step.unseen,
            ..walk.children_scene(layer, (step.transform, step.hit_clip_bounds), &space)
        };
        transform = step.transform;
        hit_clip = step.hit_clip_bounds;
    }
    None
}

struct HitWalk<'s, S> {
    sink: &'s mut S,
    holds: Option<SurfaceHolds>,
    hit_clips: Vec<HitClip>,
    pointer_input_ancestors: Vec<NodeId>,
    capture_path: SmallVec<[NodeId; 8]>,
    surface: Option<SurfaceWalk>,
    scrollable_depth: usize,
}

struct SurfaceWalk {
    target: Rc<SurfaceTarget>,
    clips: Vec<HitClip>,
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

impl<S: HitGraphSink> HitWalk<'_, S> {
    fn enter_layer(
        &mut self,
        layer: LayerRef<'_>,
        parent_transform: ProjectiveTransform,
        parent_hit_clip: Option<Rect>,
        space: &ParentSpace,
    ) -> Option<EnteredLayer> {
        if !layer.has_hit_targets() {
            return None;
        }
        // Behind a doorway the eye does not see through, nothing takes input.
        let (doorway, unseen) = Self::seen(layer, space)?;
        let transform = layer.transform_to_parent().then(parent_transform);
        // The node's handlers sit on its own rect; its clip, at its layer's
        // bounds, cuts them as it cuts what the layer holds.
        let node_rect = layer.node_rect();
        let transformed_quad = hit_quad(&transform, node_rect);
        let transformed_rect = quad_bounds(transformed_quad);

        // Inside a scene the camera's pick decides where the surfaces'
        // content takes input, whatever their flat stand-ins show: an eye
        // behind a wall still sees what lies through its doorway.
        let in_scene = space.scene.is_some();
        if !in_scene && (transformed_rect.width <= 0.0 || transformed_rect.height <= 0.0) {
            return None;
        }
        let world_to_local = match transform.inverse() {
            Some(inverse) => inverse,
            None if in_scene => ProjectiveTransform::identity(),
            None => return None,
        };

        let (entered, content, content_clip) = self.enter_content(layer, (space, doorway));
        let behind_doorway = space.behind_doorway || doorway;
        let Some((hit_clip_bounds, pushed_clip)) =
            self.push_window_clip(layer, &transform, (parent_hit_clip, in_scene))
        else {
            self.leave(entered, content_clip.pushed);
            return None;
        };

        Some(EnteredLayer {
            transform,
            hit_clip_bounds,
            pushed_clip,
            entered,
            content_clip_pushed: content_clip.pushed,
            behind_doorway,
            unseen,
            placed: PlacedNode {
                rect: transformed_rect,
                quad: transformed_quad,
                local_bounds: node_rect,
                world_to_local,
                hit_clip_bounds,
                content,
                content_clip: content_clip.bounds,
            },
        })
    }

    fn visit(
        &mut self,
        layer: LayerRef<'_>,
        parent_transform: ProjectiveTransform,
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
            self.push_node(node_id, hit, step.placed);
        }

        let pointer_input_ancestor = layer
            .hit_test()
            .filter(|hit| !hit.handlers.pointer_inputs().is_empty())
            .and_then(|_| layer.node_id());
        if let Some(node_id) = pointer_input_ancestor {
            self.pointer_input_ancestors.push(node_id);
        }
        let scrollable_ancestor = layer
            .hit_test()
            .is_some_and(|hit| hit.handlers.scrollable_container());
        if scrollable_ancestor {
            self.scrollable_depth += 1;
        }

        let children_space = ParentSpace {
            content: step.placed.content,
            content_clip: step.placed.content_clip,
            behind_doorway: step.behind_doorway,
            unseen: step.unseen,
            ..self.children_scene(layer, (step.transform, step.hit_clip_bounds), space)
        };
        for child_layer in layer.children() {
            self.visit(
                child_layer,
                step.transform,
                step.hit_clip_bounds,
                &children_space,
            );
        }

        if scrollable_ancestor {
            self.scrollable_depth -= 1;
        }
        if pointer_input_ancestor.is_some() {
            let _ = self.pointer_input_ancestors.pop();
        }

        if step.pushed_clip {
            let _ = self.hit_clips.pop();
        }
        self.leave(step.entered, step.content_clip_pushed);
    }

    fn push_node(&mut self, node_id: NodeId, hit: &HitTestNode, node: PlacedNode) {
        self.capture_path.clear();
        self.capture_path.push(node_id);
        self.capture_path
            .extend(self.pointer_input_ancestors.iter().rev().copied());
        let content_to_local = node.content.and_then(ProjectiveTransform::inverse);
        let surface =
            self.surface
                .as_ref()
                .zip(content_to_local)
                .map(|(surface, content_to_local)| SurfaceGeometry {
                    target: &surface.target,
                    content_to_local,
                    clip_bounds: node.content_clip,
                    clips: &surface.clips,
                });
        self.sink.push_hit(
            node_id,
            &self.capture_path,
            HitGeometry {
                rect: node.rect,
                quad: node.quad,
                local_bounds: node.local_bounds,
                world_to_local: node.world_to_local,
                hit_clip_bounds: node.hit_clip_bounds,
                hit_clips: &self.hit_clips,
                surface,
                in_scrollable_container: self.scrollable_depth > 0
                    || hit.handlers.scrollable_container(),
            },
            hit,
        );
    }

    fn children_scene(
        &self,
        layer: LayerRef<'_>,
        (transform, hit_clip_bounds): (ProjectiveTransform, Option<Rect>),
        space: &ParentSpace,
    ) -> ParentSpace {
        let through_portal = space
            .scene
            .as_ref()
            .is_some_and(|scene| scene.holds_scene(layer));
        let shown = if layer.wraps().is_none()
            && !through_portal
            && crate::space::scene_of(layer).is_some()
            && !hit_clip_bounds.is_some_and(|clip| {
                transform
                    .bounds_for_rect(layer.local_bounds())
                    .intersect(clip)
                    .is_none()
            }) {
            ScenePick::of(layer, transform, self.holds.as_ref()).map(Rc::new)
        } else {
            None
        };
        let (scene, scene_clips) = match shown {
            Some(pick) => (Some(pick), (hit_clip_bounds, self.hit_clips.len())),
            None => (space.scene.clone(), space.scene_clips),
        };
        ParentSpace {
            scene,
            scene_clips,
            ..ParentSpace::default()
        }
    }

    fn enter_surface(
        &mut self,
        layer: LayerRef<'_>,
        space: &ParentSpace,
    ) -> Option<Option<SurfaceWalk>> {
        let pick = space.scene.as_ref()?;
        let index = pick.index_of(layer)?;
        let (outer_clip_bounds, outer_clip_count) = space.scene_clips;
        let target = Rc::new(SurfaceTarget {
            pick: Rc::clone(pick),
            index,
            outer_clip_bounds,
            outer_clips: self.hit_clips[..outer_clip_count.min(self.hit_clips.len())].to_vec(),
        });
        Some(self.surface.replace(SurfaceWalk {
            target,
            clips: Vec::new(),
        }))
    }

    fn doorway(layer: LayerRef<'_>, space: &ParentSpace) -> Option<bool> {
        let Some(pick) = space.scene.as_ref().filter(|pick| pick.holds_scene(layer)) else {
            return Some(false);
        };
        pick.sees_scene(layer).then_some(true)
    }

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

    fn enter_content(
        &mut self,
        layer: LayerRef<'_>,
        (space, doorway): (&ParentSpace, bool),
    ) -> (
        Option<Option<SurfaceWalk>>,
        Option<ProjectiveTransform>,
        ContentClip,
    ) {
        if doorway {
            let unclipped = ContentClip {
                bounds: None,
                pushed: false,
            };
            return (Some(self.surface.take()), None, unclipped);
        }
        let entered = self.enter_surface(layer, space);
        // A surface's content starts a space of its own, which the clips of
        // the content above do not cut.
        let (content, above) = match entered {
            Some(_) => (Some(ProjectiveTransform::identity()), None),
            None => (
                space
                    .content
                    .map(|parent| layer.transform_to_parent().then(parent)),
                space.content_clip,
            ),
        };
        let content_clip = self.push_content_clip(layer, content, above);
        (entered, content, content_clip)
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
        let quad = hit_quad(transform, local_clip);
        let bounds = quad_bounds(quad);
        let resolved = resolve_clip(parent_hit_clip, Some(bounds));
        if resolved.is_some_and(|clip| clip.is_empty()) {
            return None;
        }
        self.hit_clips.push(HitClip { quad, bounds });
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
        let (Some(surface), Some(content)) = (self.surface.as_mut(), content) else {
            return unclipped;
        };
        let Some(local_clip) = layer.clip_rect() else {
            return unclipped;
        };
        let quad = hit_quad(&content, local_clip);
        let bounds = quad_bounds(quad);
        surface.clips.push(HitClip { quad, bounds });
        ContentClip {
            bounds: resolve_clip(parent_clip, Some(bounds)),
            pushed: true,
        }
    }

    fn leave(&mut self, entered: Option<Option<SurfaceWalk>>, pushed_content_clip: bool) {
        if pushed_content_clip && let Some(surface) = self.surface.as_mut() {
            let _ = surface.clips.pop();
        }
        if let Some(previous) = entered {
            self.surface = previous;
        }
    }
}

struct EnteredLayer {
    transform: ProjectiveTransform,
    hit_clip_bounds: Option<Rect>,
    pushed_clip: bool,
    entered: Option<Option<SurfaceWalk>>,
    content_clip_pushed: bool,
    behind_doorway: bool,
    unseen: bool,
    placed: PlacedNode,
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

struct ContentClip {
    bounds: Option<Rect>,
    pushed: bool,
}

fn hit_quad(transform: &ProjectiveTransform, rect: Rect) -> [[f32; 2]; 4] {
    if transform.rect_in_front(rect) {
        return transform.map_rect(rect);
    }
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
