use std::{
    cell::{Cell, Ref, RefCell},
    rc::Rc,
};

use cranpose_core::{
    MemoryApplier, NodeId,
    collections::map::{HashMap, HashSet},
};
use cranpose_foundation::{MINIMUM_TOUCH_TARGET_SIZE, PointerEvent, PointerEventKind};
use cranpose_ui::{LayoutNode, ModifierNodeSlices, SubcomposeLayoutNode};
use cranpose_ui_graphics::{Point, PointerIcon, Rect, RoundedCornerShape, shared_sort, space::Ray};

#[cfg(feature = "layer-tree")]
use crate::graph::LayerNode;
use crate::{
    HitTestTarget, RenderScene, SceneUpdates,
    graph::ProjectiveTransform,
    left_nodes::LeftNodes,
    scene_pick::{ScenePick, SurfaceHolds},
    scene_store::{LayerRef, RecordEvents, SceneStore},
};

/// Counters and once-only warnings that a scene collects while it dispatches pointer events.
pub struct RenderDiagnostics {
    reported_warnings: RefCell<HashSet<&'static str>>,
    live_modifier_slice_lookup_miss_count: Cell<usize>,
}

impl RenderDiagnostics {
    /// Creates diagnostics with no warnings reported and no lookup misses counted.
    pub fn new() -> Self {
        Self {
            reported_warnings: RefCell::new(HashSet::default()),
            live_modifier_slice_lookup_miss_count: Cell::new(0),
        }
    }

    /// Returns true the first time it is called with `key`, so that a warning is reported once.
    pub fn claim_warning_once(&self, key: &'static str) -> bool {
        self.reported_warnings.borrow_mut().insert(key)
    }

    /// Counts one pointer dispatch that fell back to the captured modifier slices because the live
    /// node could not be found.
    pub fn record_live_modifier_slice_lookup_miss(&self) {
        self.live_modifier_slice_lookup_miss_count.set(
            self.live_modifier_slice_lookup_miss_count
                .get()
                .saturating_add(1),
        );
    }

    /// Number of pointer dispatches that did not find the live node and used the modifier slices
    /// captured at build time instead.
    pub fn live_modifier_slice_lookup_miss_count(&self) -> usize {
        self.live_modifier_slice_lookup_miss_count.get()
    }
}

impl Default for RenderDiagnostics {
    fn default() -> Self {
        Self::new()
    }
}

/// A clip that cuts a hit target, kept as a transformed rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitClip {
    /// The clip rectangle after the layer transforms, as four corners in window space.
    pub quad: [[f32; 2]; 4],
    /// Axis-aligned bounds of `quad` in window coordinates.
    pub bounds: Rect,
}

/// A mesh surface of a scene, as the hit targets on its content see it:
/// the scene's pick, which surface it is, and the clips above it.
pub struct SurfaceTarget {
    /// Finds the surface and content point a window point shows.
    pub pick: Rc<ScenePick>,
    /// The surface's index in `pick`: of its layer's owner mesh.
    pub index: usize,
    /// Axis-aligned bounds of the clips above the surface, in window space.
    pub outer_clip_bounds: Option<Rect>,
    /// The clips above the surface, as quads in window space.
    pub outer_clips: Vec<HitClip>,
}

const WINDOW_BOUNDS_STEPS: u16 = 2;

impl SurfaceTarget {
    /// Where `local`, a rect of a target's own space into which
    /// `content_to_local` maps the surface's content, shows in the window:
    /// the bounds of a grid of its points in front of the eye; `None` when
    /// none is.
    pub fn window_bounds(
        &self,
        content_to_local: &ProjectiveTransform,
        local: Rect,
    ) -> Option<Rect> {
        let local_to_content = content_to_local.inverse()?;
        let steps = f32::from(WINDOW_BOUNDS_STEPS);
        let grid = (0..=WINDOW_BOUNDS_STEPS)
            .flat_map(|row| (0..=WINDOW_BOUNDS_STEPS).map(move |column| (row, column)));
        grid.filter_map(|(row, column)| {
            let point = Point::new(
                local.x + local.width * f32::from(column) / steps,
                local.y + local.height * f32::from(row) / steps,
            );
            let content = local_to_content.map_point(point);
            self.pick.window_point(self.index, content)
        })
        .map(|point| Rect {
            x: point.x,
            y: point.y,
            width: 0.0,
            height: 0.0,
        })
        .reduce(|bounds, point| bounds.union(point))
    }
}

/// Where a hit target on a mesh surface lies on the surface's content.
#[derive(Clone, Copy)]
pub struct SurfaceGeometry<'a> {
    /// The surface the target is on.
    pub target: &'a Rc<SurfaceTarget>,
    /// Maps the surface's content into the node's local space.
    pub content_to_local: ProjectiveTransform,
    /// Axis-aligned bounds of the clips within the surface, in content
    /// space, or `None` when none clips.
    pub clip_bounds: Option<Rect>,
    /// The clips within the surface, as quads in content space.
    pub clips: &'a [HitClip],
}

impl SurfaceGeometry<'_> {
    /// Where `local`, a rect of the target's own space, shows in the window.
    pub fn window_bounds(&self, local: Rect) -> Option<Rect> {
        self.target.window_bounds(&self.content_to_local, local)
    }
}

/// Geometry for a hit target, borrowing the clip chain until the sink records it.
#[derive(Clone, Copy)]
pub struct HitGeometry<'a> {
    /// Axis-aligned bounds of `quad` in window coordinates.
    pub rect: Rect,
    /// The node's rectangle after the layer transforms, as four corners in window space.
    pub quad: [[f32; 2]; 4],
    /// The node's own rectangle in its local space.
    pub local_bounds: Rect,
    /// Maps window coordinates into the node's local space.
    pub world_to_local: ProjectiveTransform,
    /// Axis-aligned bounds of the ancestors' clips in window space, or `None` when none clips.
    pub hit_clip_bounds: Option<Rect>,
    /// Clips of the ancestors that cut the target, as transformed quads in window space.
    pub hit_clips: &'a [HitClip],
    /// For a target on a mesh surface, where it lies on the surface's
    /// content. The window-space fields above then hold the surface's flat
    /// stand-in, exact only on a flat mesh; the surface decides the hit.
    pub surface: Option<SurfaceGeometry<'a>>,
}

/// What a hit target answers with: the shape that narrows its bounds, and the
/// node's modifier slices, which hold the pointer handlers it dispatches to
/// and the pointer icon it asks for while hovered.
pub struct HitTargetSpec<'a> {
    /// Narrows the target's rectangle to a rounded shape, so a point in a
    /// corner cutout misses it.
    pub shape: Option<RoundedCornerShape>,
    /// The node's slices, shared by the target rather than copied.
    pub handlers: &'a Rc<ModifierNodeSlices>,
}

/// A hit target in window space: the node's geometry, clips and pointer handlers.
#[derive(Clone)]
pub struct HitRegion {
    /// The layout node that owns the target.
    pub node_id: NodeId,
    /// Nodes that keep receiving the move, up and cancel events of a gesture that starts here: this
    /// node first, then its pointer-input ancestors from the nearest outward.
    pub capture_path: Vec<NodeId>,
    /// Axis-aligned bounds of `quad` in window coordinates.
    pub rect: Rect,
    /// The node's rectangle after the layer transforms, as four corners in window space.
    pub quad: [[f32; 2]; 4],
    /// The node's own rectangle in its local space.
    pub local_bounds: Rect,
    /// Maps window coordinates into the node's local space.
    pub world_to_local: ProjectiveTransform,
    /// Rounded shape that narrows the target's rectangle, or `None` for a plain rectangle.
    pub shape: Option<RoundedCornerShape>,
    /// The node's modifier slices, shared with the scene: its pointer
    /// handlers and pointer icon.
    pub handlers: Rc<ModifierNodeSlices>,
    /// Draw order of the target. A larger value is drawn later and is hit first.
    pub z_index: usize,
    /// Axis-aligned bounds of the ancestors' clips in window space, or `None` when none clips.
    pub hit_clip_bounds: Option<Rect>,
    /// Clips of the ancestors that cut this target, as transformed quads in window space.
    pub hit_clips: Vec<HitClip>,
    surface: Option<Rc<SurfaceRegion>>,
    diagnostics: Rc<RenderDiagnostics>,
}

struct SurfaceRegion {
    target: Rc<SurfaceTarget>,
    content_to_local: ProjectiveTransform,
    clip_bounds: Option<Rect>,
    clips: Vec<HitClip>,
}

impl SurfaceRegion {
    fn local_point(&self, window: Point) -> Option<Point> {
        let target = &self.target;
        if target
            .outer_clip_bounds
            .is_some_and(|clip| !clip.contains(window.x, window.y))
            || !target
                .outer_clips
                .iter()
                .all(|clip| point_in_quad(window, clip.quad))
        {
            return None;
        }
        self.local_in(target.pick.content_point(window, target.index)?)
    }

    fn local_point_along(&self, ray: Ray) -> Option<Point> {
        let target = &self.target;
        self.local_in(target.pick.content_point_along(ray, target.index)?)
    }

    fn local_in(&self, content: Point) -> Option<Point> {
        if self
            .clip_bounds
            .is_some_and(|clip| !clip.contains(content.x, content.y))
            || !self
                .clips
                .iter()
                .all(|clip| point_in_quad(content, clip.quad))
        {
            return None;
        }
        self.content_to_local.map_point_in_front(content)
    }

    fn drag_point(&self, event: &PointerEvent) -> Option<Point> {
        let target = &self.target;
        let content = match event.ray {
            Some(ray) => target.pick.drag_point_along(ray, target.index)?,
            None => target
                .pick
                .drag_point(event.global_position, target.index)?,
        };
        Some(self.content_to_local.map_point(content))
    }

    // Where the event's pointer was at the previous event of its press, on the surface as it
    // stands now. A ray holds no previous ray, so only a pointer on the window has such a place.
    fn previous_drag_point(&self, event: &PointerEvent) -> Option<Point> {
        let target = &self.target;
        let window = event
            .previous_global_position
            .filter(|_| event.ray.is_none())?;
        let content = target.pick.drag_point(window, target.index)?;
        Some(self.content_to_local.map_point(content))
    }
}

struct HitRegionInit<'a> {
    node_id: NodeId,
    capture_path: Vec<NodeId>,
    geometry: HitGeometry<'a>,
    clip_buffer: Vec<HitClip>,
    shape: Option<RoundedCornerShape>,
    handlers: Rc<ModifierNodeSlices>,
    z_index: usize,
    diagnostics: Rc<RenderDiagnostics>,
}

impl HitRegion {
    fn with_diagnostics(init: HitRegionInit<'_>) -> Self {
        let HitRegionInit {
            node_id,
            capture_path,
            geometry,
            clip_buffer: mut hit_clips,
            shape,
            handlers,
            z_index,
            diagnostics,
        } = init;
        let HitGeometry {
            rect,
            quad,
            local_bounds,
            world_to_local,
            hit_clip_bounds,
            hit_clips: clips,
            surface,
        } = geometry;
        hit_clips.extend_from_slice(clips);
        Self {
            node_id,
            capture_path,
            rect,
            quad,
            local_bounds,
            world_to_local,
            shape,
            handlers,
            z_index,
            hit_clip_bounds,
            hit_clips,
            surface: surface.map(|surface| {
                Rc::new(SurfaceRegion {
                    target: Rc::clone(surface.target),
                    content_to_local: surface.content_to_local,
                    clip_bounds: surface.clip_bounds,
                    clips: surface.clips.to_vec(),
                })
            }),
            diagnostics,
        }
    }

    pub(crate) fn from_spec(
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        target: HitTargetSpec<'_>,
        diagnostics: &Rc<RenderDiagnostics>,
    ) -> Option<Self> {
        let HitTargetSpec { shape, handlers } = target;
        if handlers.pointer_inputs().is_empty() && handlers.pointer_icon().is_none() {
            return None;
        }
        Some(Self::with_diagnostics(HitRegionInit {
            node_id,
            capture_path: capture_path.to_vec(),
            geometry,
            clip_buffer: Vec::with_capacity(geometry.hit_clips.len()),
            shape,
            handlers: Rc::clone(handlers),
            z_index: 0,
            diagnostics: Rc::clone(diagnostics),
        }))
    }

    fn contains(&self, x: f32, y: f32) -> bool {
        if let Some(surface) = &self.surface {
            return surface
                .local_point(Point { x, y })
                .is_some_and(|local| self.contains_local(local));
        }
        if !self.rect.contains(x, y) {
            return false;
        }

        if let Some(clip_bounds) = self.hit_clip_bounds
            && !clip_bounds.contains(x, y)
        {
            return false;
        }

        let point = Point { x, y };
        if !point_in_quad(point, self.quad) {
            return false;
        }

        for clip in &self.hit_clips {
            if !point_in_quad(point, clip.quad) {
                return false;
            }
        }

        let Some(local_point) = self.world_to_local.map_point_in_front(point) else {
            return false;
        };
        self.contains_local(local_point)
    }

    fn contains_local(&self, local_point: Point) -> bool {
        if let Some(shape) = self.shape {
            point_in_rounded_rect(local_point, self.local_bounds, shape)
        } else {
            self.local_bounds.contains(local_point.x, local_point.y)
        }
    }

    fn reach_distance(&self, x: f32, y: f32) -> Option<f32> {
        if self.handlers.pointer_inputs().is_empty() || self.surface.is_some() {
            return None;
        }
        if let Some(clip_bounds) = self.hit_clip_bounds
            && !clip_bounds.contains(x, y)
        {
            return None;
        }
        let grow_x = ((MINIMUM_TOUCH_TARGET_SIZE - self.rect.width) / 2.0).max(0.0);
        let grow_y = ((MINIMUM_TOUCH_TARGET_SIZE - self.rect.height) / 2.0).max(0.0);
        if grow_x <= 0.0 && grow_y <= 0.0 {
            return None;
        }
        let right = self.rect.x + self.rect.width;
        let bottom = self.rect.y + self.rect.height;
        let in_reach = x >= self.rect.x - grow_x
            && x <= right + grow_x
            && y >= self.rect.y - grow_y
            && y <= bottom + grow_y;
        if !in_reach {
            return None;
        }
        let dx = (self.rect.x - x).max(x - right).max(0.0);
        let dy = (self.rect.y - y).max(y - bottom).max(0.0);
        Some(dx * dx + dy * dy)
    }

    fn localize_event(&self, event: &PointerEvent) -> PointerEvent {
        let local = |point: Point| Point {
            x: point.x - self.local_bounds.x,
            y: point.y - self.local_bounds.y,
        };
        // The previous place maps as the place of now does, through the node as it stands now, so a
        // node that moves under the pointer reads the pointer's whole travel
        if let Some(surface) = &self.surface
            && let Some(on_surface) = surface.drag_point(event)
        {
            return event.copy_with_local_positions(
                local(on_surface),
                surface.previous_drag_point(event).map(local),
            );
        }
        let in_root = |point: Point| local(self.world_to_local.map_point(point));
        event.copy_with_local_positions(
            in_root(event.global_position),
            event.previous_global_position.map(in_root),
        )
    }

    fn dispatch_modifier_slices(&self, modifier_slices: &ModifierNodeSlices, event: PointerEvent) {
        if should_skip_consumed_event(&event) {
            return;
        }

        modifier_slices.dispatch_pointer_event(self.localize_event(&event));
    }

    fn live_modifier_slices(&self, applier: &mut MemoryApplier) -> Option<Rc<ModifierNodeSlices>> {
        if let Ok(modifier_slices) =
            applier.with_node::<LayoutNode, _>(self.node_id, |node| node.modifier_slices_snapshot())
        {
            return Some(modifier_slices);
        }

        applier
            .with_node::<SubcomposeLayoutNode, _>(self.node_id, |node| {
                node.modifier_slices_snapshot()
            })
            .ok()
    }
}

fn delivers_after_consumption(event: &PointerEvent) -> bool {
    matches!(event.kind, PointerEventKind::Up | PointerEventKind::Cancel)
        || (event.kind == PointerEventKind::Move
            && event.buttons != cranpose_foundation::PointerButtons::NONE)
}

fn should_skip_consumed_event(event: &PointerEvent) -> bool {
    event.is_consumed() && !delivers_after_consumption(event)
}

impl HitTestTarget for HitRegion {
    fn node_id(&self) -> NodeId {
        self.node_id
    }

    fn pointer_icon(&self) -> Option<PointerIcon> {
        self.handlers.pointer_icon().cloned()
    }

    fn capture_path(&self) -> Vec<NodeId> {
        self.capture_path.clone()
    }

    fn dispatch(&self, event: PointerEvent) {
        self.dispatch_modifier_slices(&self.handlers, event);
    }

    fn dispatch_with_applier(&self, applier: &mut MemoryApplier, event: PointerEvent) {
        if let Some(modifier_slices) = self.live_modifier_slices(applier) {
            self.dispatch_modifier_slices(modifier_slices.as_ref(), event);
            return;
        }

        self.diagnostics.record_live_modifier_slice_lookup_miss();
        self.dispatch_modifier_slices(&self.handlers, event);
    }
}

#[derive(Default)]
struct HitBuffers {
    hit_clips: Vec<HitClip>,
    capture_path: Vec<NodeId>,
}

// The hit targets of a scene's records in draw order, the last drawn at the
// end, and the storage the next collection of them reuses.
#[derive(Default)]
struct HitList {
    hits: Vec<HitRegion>,
    buffers: Vec<HitBuffers>,
    // The draw order index the next pushed target receives.
    next_z: usize,
    // Where in `hits` the target of each node lies.
    node_index: HashMap<NodeId, usize>,
    // The records changed a target since the list was collected: the next
    // query collects it again.
    stale: bool,
}

impl HitList {
    // Removes the targets, releases their handlers and keeps their storage.
    fn clear(&mut self) {
        self.buffers.clear();
        for hit in self.hits.drain(..) {
            let mut buffers = HitBuffers {
                hit_clips: hit.hit_clips,
                capture_path: hit.capture_path,
            };
            buffers.hit_clips.clear();
            buffers.capture_path.clear();
            self.buffers.push(buffers);
        }
        self.node_index.clear();
        self.next_z = 0;
    }
}

pub(crate) struct HitTargets<'a> {
    list: &'a mut HitList,
    diagnostics: &'a Rc<RenderDiagnostics>,
    pub(crate) holds: &'a SurfaceHolds,
}

impl HitTargets<'_> {
    pub(crate) fn push(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        target: HitTargetSpec<'_>,
    ) {
        let HitTargetSpec { shape, handlers } = target;
        if handlers.pointer_inputs().is_empty() && handlers.pointer_icon().is_none() {
            return;
        }
        let list = &mut *self.list;
        let mut buffers = list.buffers.pop().unwrap_or_default();
        buffers.capture_path.extend_from_slice(capture_path);

        let z_index = list.next_z;
        list.next_z += 1;
        let hit_index = list.hits.len();
        list.hits.push(HitRegion::with_diagnostics(HitRegionInit {
            node_id,
            capture_path: buffers.capture_path,
            geometry,
            clip_buffer: buffers.hit_clips,
            shape,
            handlers: Rc::clone(handlers),
            z_index,
            diagnostics: Rc::clone(self.diagnostics),
        }));
        list.node_index.insert(node_id, hit_index);
    }
}

/// The records a window draws together with the hit targets built from them.
pub struct Scene {
    store: SceneStore,
    // Collected from the store when a query first needs them after it
    // changed: a frame that moves a target and takes no pointer input does
    // not walk the store for targets.
    hits: RefCell<HitList>,
    // Kept through collections of the hit targets.
    pub(crate) holds: SurfaceHolds,
    diagnostics: Rc<RenderDiagnostics>,
    // The updates that moved a layer with no layout pass, and the rebuilds,
    // which may have.
    layer_moves: u64,
    left_nodes: LeftNodes,
}

/// How many hit targets a [`Scene`] holds and has room for, and the same for
/// its index of them by node, for debugging memory use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HitStorage {
    /// Hit targets held.
    pub hits_len: usize,
    /// Room reserved for hit targets.
    pub hits_capacity: usize,
    /// Nodes indexed.
    pub node_index_len: usize,
    /// Room reserved in the node index.
    pub node_index_capacity: usize,
}

impl Scene {
    /// Creates an empty scene with no records and no hit targets.
    pub fn new() -> Self {
        let mut store = SceneStore::new();
        store.follow(RecordEvents::LEAVES);
        Self {
            left_nodes: LeftNodes::default(),
            store,
            hits: RefCell::default(),
            holds: SurfaceHolds::default(),
            diagnostics: Rc::new(RenderDiagnostics::new()),
            layer_moves: 0,
        }
    }

    /// The diagnostics shared by the scene and its hit targets.
    pub fn diagnostics(&self) -> &RenderDiagnostics {
        self.diagnostics.as_ref()
    }

    /// The records the scene draws.
    pub fn store(&self) -> &SceneStore {
        &self.store
    }

    /// Keeps the changes of the kinds in `events` for the scene's readers
    /// from the next update on, beside the leaves the scene reads itself;
    /// see [`SceneStore::follow`].
    pub fn follow(&mut self, events: RecordEvents) {
        self.store.follow(events | RecordEvents::LEAVES);
    }

    /// Works out the reach of the records a change left stale; see
    /// [`SceneStore::refresh_reach`].
    #[cfg(feature = "window-damage")]
    pub fn refresh_reach(&mut self) {
        self.store.refresh_reach();
    }

    /// The root record, `None` while the scene is empty.
    pub fn root_layer(&self) -> Option<LayerRef<'_>> {
        self.store.root_layer()
    }

    /// Writes the layer tree `root` describes in place of the scene's
    /// records. The hit targets follow it.
    #[cfg(feature = "layer-tree")]
    pub fn describe(&mut self, root: &LayerNode) {
        self.store.describe(root);
        self.hits.get_mut().stale = true;
        self.layer_moves += 1;
    }

    /// Runs `edit` on the scene's records in a new update. The hit targets
    /// follow them.
    pub fn edit_store(&mut self, edit: impl FnOnce(&mut SceneStore)) {
        self.store.begin_update();
        edit(&mut self.store);
        self.store.finish_update();
        self.hits.get_mut().stale = true;
        self.layer_moves += 1;
    }

    /// Lowers the layout tree below `root` again from the applier, its records
    /// reusing the scene's storage. The hit targets follow it.
    pub fn rebuild_from_applier(&mut self, applier: &MemoryApplier, root: NodeId) {
        self.hits.get_mut().stale = true;
        self.layer_moves += 1;
        if crate::scene_builder::rebuild_from_applier(applier, root, &mut self.store) {
            crate::scene_builder::publish_space(applier, &self.store);
        }
    }

    // The hit targets, collected from the records first when they changed since
    // they were.
    fn fresh_hits(&self) -> Ref<'_, HitList> {
        if self.hits.borrow().stale {
            let mut list = self.hits.borrow_mut();
            list.clear();
            list.stale = false;
            self.holds.collect_again();
            if let Some(root) = self.store.root_layer() {
                crate::hit_graph::collect_hits_from_graph(
                    root,
                    ProjectiveTransform::identity(),
                    &mut HitTargets {
                        list: &mut list,
                        diagnostics: &self.diagnostics,
                        holds: &self.holds,
                    },
                    None,
                );
            }
        }
        self.hits.borrow()
    }

    /// The hit targets in draw order, the last drawn at the end.
    pub fn hit_targets(&self) -> Vec<HitRegion> {
        self.fresh_hits().hits.clone()
    }

    /// How much storage the hit targets take.
    pub fn hit_storage(&self) -> HitStorage {
        let list = self.hits.borrow();
        HitStorage {
            hits_len: list.hits.len(),
            hits_capacity: list.hits.capacity(),
            node_index_len: list.node_index.len(),
            node_index_capacity: list.node_index.capacity(),
        }
    }

    /// Applies content and layer-property changes to the scene's records
    /// in place and returns `true`, or rebuilds the scene and returns
    /// `false`: for empty updates, an empty scene or an update that cannot
    /// be applied in place. The hit targets follow the records when the
    /// update changed a hit target or the geometry above one: each updated
    /// layer compares its hit state, and the layers beneath one built again,
    /// before and after.
    pub fn update_from_applier(
        &mut self,
        applier: &MemoryApplier,
        root: NodeId,
        updates: SceneUpdates<'_>,
    ) -> bool {
        let report = crate::scene_builder::update_from_applier(applier, &mut self.store, updates);
        if updates.is_empty() || !report.applied() {
            self.rebuild_from_applier(applier, root);
            return false;
        }
        crate::scene_builder::publish_space(applier, &self.store);
        if report.hit_graph_dirty {
            self.hits.get_mut().stale = true;
        }
        self.layer_moves += u64::from(report.layers_moved);
        true
    }

    // Adds an interactive target in draw order, ignoring targets that neither
    // handle a pointer nor name a pointer icon.
    pub(crate) fn push_hit(
        &mut self,
        node_id: NodeId,
        capture_path: &[NodeId],
        geometry: HitGeometry<'_>,
        target: HitTargetSpec<'_>,
    ) {
        HitTargets {
            list: self.hits.get_mut(),
            diagnostics: &self.diagnostics,
            holds: &self.holds,
        }
        .push(node_id, capture_path, geometry, target);
    }

    // Removes all hit targets and releases their handlers while retaining
    // their storage.
    fn clear_hits(&mut self) {
        let list = self.hits.get_mut();
        list.clear();
        list.stale = false;
    }
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderScene for Scene {
    type HitTarget = HitRegion;

    fn clear(&mut self) {
        self.store.clear();
        self.clear_hits();
    }

    fn trim(&mut self) -> bool {
        crate::scene_builder::trim_dirty_room();
        let rebuild = self.store.trim();
        if rebuild {
            self.clear();
            self.store.trim();
        }
        rebuild
    }

    fn hit_test(&self, x: f32, y: f32) -> Vec<Self::HitTarget> {
        let list = self.fresh_hits();
        let mut hit_indices: Vec<usize> = list
            .hits
            .iter()
            .enumerate()
            .filter_map(|(index, hit)| hit.contains(x, y).then_some(index))
            .collect();

        shared_sort::sort_positions(&mut hit_indices, &mut |a, b| {
            list.hits[b].z_index.cmp(&list.hits[a].z_index)
        });
        hit_indices
            .into_iter()
            .map(|index| list.hits[index].clone())
            .collect()
    }

    fn hit_test_near(&self, x: f32, y: f32) -> Option<Self::HitTarget> {
        self.fresh_hits()
            .hits
            .iter()
            .filter_map(|hit| hit.reach_distance(x, y).map(|distance| (distance, hit)))
            .min_by(|(near, hit), (other_near, other)| {
                near.total_cmp(other_near)
                    .then_with(|| other.z_index.cmp(&hit.z_index))
            })
            .map(|(_, hit)| hit.clone())
    }

    fn find_target(&self, node_id: NodeId) -> Option<Self::HitTarget> {
        let hits = self.hits.borrow();
        if !hits.stale {
            return hits
                .node_index
                .get(&node_id)
                .and_then(|&index| hits.hits.get(index))
                .cloned();
        }
        drop(hits);
        let root = self.store.root_layer()?;
        let target = self.store.layer(self.store.record_of(node_id)?);
        crate::hit_graph::find_hit_target_in_graph(root, target, &self.holds, &self.diagnostics)
    }

    fn hit_test_ray(&self, scene: NodeId, ray: Ray) -> Vec<Self::HitTarget> {
        let list = self.fresh_hits();
        let mut hit: Vec<&HitRegion> = list
            .hits
            .iter()
            .filter(|hit| {
                hit.surface.as_ref().is_some_and(|surface| {
                    surface.target.pick.scene() == Some(scene)
                        && surface
                            .local_point_along(ray)
                            .is_some_and(|local| hit.contains_local(local))
                })
            })
            .collect();
        shared_sort::sort_by(&mut hit, |a, b| b.z_index.cmp(&a.z_index));
        hit.into_iter().cloned().collect()
    }

    fn visit_meshes(&self, under: NodeId, visit: &mut dyn FnMut(&crate::space::MeshVisit<'_>)) {
        let layer = self
            .store
            .root_layer()
            .and_then(|root| crate::space::layer_of_node(root, under));
        if let Some(layer) = layer {
            crate::space::visit_meshes(layer, visit);
        }
    }

    fn surface_windows(&self, visit: &mut dyn FnMut(NodeId, ProjectiveTransform)) {
        let Some(root_layer) = self.store.root_layer() else {
            return;
        };
        let root = ProjectiveTransform::identity();
        crate::space::for_each_window_eye(root_layer, root, &mut |_, view, to_window| {
            // The owner of a layer drawn on several meshes places it.
            for seen in view.surfaces.iter().filter(|seen| seen.mesh == 0) {
                if let (Some(node_id), Some(content)) = (
                    seen.layer.node_id(),
                    view.content_to_window(seen, to_window),
                ) {
                    visit(node_id, content);
                }
            }
        });
    }

    fn surface_window_bounds(&self, node_id: NodeId) -> Option<Rect> {
        let hit = self.find_target(node_id)?;
        let surface = hit.surface.as_ref()?;
        surface
            .target
            .window_bounds(&surface.content_to_local, hit.local_bounds)
    }

    fn node_window_bounds(&self, visit: &mut dyn FnMut(NodeId, Rect)) {
        let Some(root) = self.store.root_layer() else {
            return;
        };
        let mut surfaces = HashMap::default();
        self.surface_windows(&mut |node_id, content| {
            surfaces.insert(node_id, content);
        });
        crate::node_window_bounds::for_each_node_window_bounds(
            root,
            ProjectiveTransform::identity(),
            &surfaces,
            visit,
        );
    }

    fn layer_moves(&self) -> u64 {
        self.layer_moves
    }

    fn draws(&self, node: NodeId) -> bool {
        self.store.record_of(node).is_some()
    }

    fn drawn_parent(&self, node: NodeId) -> Option<NodeId> {
        self.store.drawn_parent(node)
    }

    fn read_left_nodes(&mut self, left: &mut Vec<NodeId>) -> bool {
        self.left_nodes.read(&self.store, left)
    }
}

fn point_in_rounded_rect(point: Point, rect: Rect, shape: RoundedCornerShape) -> bool {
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

fn point_in_quad(point: Point, quad: [[f32; 2]; 4]) -> bool {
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
#[path = "tests/graph_scene_tests.rs"]
mod tests;
