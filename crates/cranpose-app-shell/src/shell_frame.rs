use super::*;

mod dev_overlay;
mod dirty_routing;
mod draw_observations;
mod frame_telemetry;
mod layout_phase;
mod trim;
pub(crate) use dev_overlay::{DevOverlay, draw_dev_overlay};
pub(crate) use dirty_routing::SurfaceRoutingScratch;
use dirty_routing::{SurfaceDirtyLane, route_nodes_by_surface};
use frame_telemetry::{
    FrameStages, RenderPhaseDirtyDiagnostics, frame_stage_telemetry_threshold_ms,
    log_frame_stage_telemetry, log_render_phase_dirty_diagnostics,
    render_phase_dirty_diagnostics_enabled,
};
pub(crate) use trim::RestTrim;

use crate::surface::SceneRecords;

// A frame runs its phases in order: composition, layout, render. Each phase
// takes the token of the phase before it, and only that phase makes its
// token, so a frame that renders before it lays out does not compile.

// What composition left for the frame.
pub(crate) struct Composed {
    attempted: bool,
    recomposed: bool,
}

impl Composed {
    // A frame that starts without composition.
    pub(crate) const SKIPPED: Self = Self {
        attempted: false,
        recomposed: false,
    };

    // Whether composition reconciled the tree.
    pub(crate) fn attempted(&self) -> bool {
        self.attempted
    }

    // Whether the reconcile changed anything.
    pub(crate) fn recomposed(&self) -> bool {
        self.recomposed
    }
}

// The tree laid out after composition, and whether the frame recomposed
// before or during layout.
struct LaidOut {
    recomposed: bool,
}

#[derive(Copy, Clone, Debug)]
enum DispatchInvalidationKind {
    Pointer,
    Focus,
}

#[derive(Clone, Copy)]
struct FrameDirt {
    render_dirty: bool,
    pointer_dirty: bool,
    attributed: bool,
    recomposed_this_frame: bool,
}

#[derive(Clone, Copy)]
struct SurfaceDirt {
    draw_repass_pending: bool,
    render_only_dirty: bool,
    visual_only_partial_dirty: bool,
    needs_scene_rebuild: bool,
    use_partial_update: bool,
}

impl SurfaceDirt {
    fn classify<R: Renderer>(
        surface: &mut RootSurface<R>,
        frame: FrameDirt,
        scene_dirty: bool,
        draw_repass_pending: bool,
    ) -> Self {
        let structural_dirty = !surface.structural_scene_nodes.is_empty();
        let layout_changed = !surface.scene_updates.is_empty();
        let has_partial = surface.has_dirty_nodes();
        let render_only_dirty =
            frame.render_dirty && !frame.attributed && !has_partial && !draw_repass_pending;
        let draws_changed = !(surface.scoped_draw_nodes.is_empty()
            && surface.scoped_layer_property_nodes.is_empty());
        let visual_only_partial_dirty = draws_changed
            && !layout_changed
            && !frame.pointer_dirty
            && !frame.recomposed_this_frame
            && !structural_dirty;
        let scoped_scene_dirty = scene_dirty && layout_changed;
        let full_scene_dirty = scene_dirty && !scoped_scene_dirty && !visual_only_partial_dirty;
        let needs_scene_rebuild = full_scene_dirty || has_partial || draw_repass_pending;
        let use_partial_update = has_partial && !render_only_dirty && !full_scene_dirty;
        add_draw_updates(surface, frame.pointer_dirty);
        Self {
            draw_repass_pending,
            render_only_dirty,
            visual_only_partial_dirty,
            needs_scene_rebuild,
            use_partial_update,
        }
    }

    fn use_partial_update(self) -> bool {
        self.use_partial_update
    }

    fn use_visual_update(self) -> bool {
        self.use_partial_update && self.visual_only_partial_dirty
    }

    fn rebuild_path(self) -> &'static str {
        if self.use_visual_update() {
            "visual-update"
        } else if self.use_partial_update() {
            "update"
        } else {
            "rebuild"
        }
    }

    fn log<R: Renderer>(
        self,
        surface: &RootSurface<R>,
        frame: FrameDirt,
        scene_dirty: bool,
        path: &str,
    ) {
        log_render_phase_dirty_diagnostics(RenderPhaseDirtyDiagnostics {
            render_dirty: frame.render_dirty,
            pointer_dirty: frame.pointer_dirty,
            scene_dirty,
            draw_repass_pending: self.draw_repass_pending,
            draw_dirty_nodes: surface.scoped_draw_nodes.len(),
            layer_property_nodes: surface.scoped_layer_property_nodes.len(),
            structural_dirty_nodes: surface.structural_scene_nodes.len(),
            scene_updates: surface.scene_updates.len(),
            dirty_node_ids: render_phase_dirty_diagnostics_enabled().then(|| {
                format!(
                    "draw={:?} layers={:?} structural={:?} updates={:?}",
                    surface.scoped_draw_nodes,
                    surface.scoped_layer_property_nodes,
                    surface.structural_scene_nodes,
                    surface.scene_updates,
                )
            }),
            render_only_dirty: self.render_only_dirty,
            recomposed_this_frame: frame.recomposed_this_frame,
            path,
        });
    }
}

// Adds to the updates of the layout passes those of the nodes whose draws,
// layer properties or children changed. A node in two of the lists stays in
// both: the scene merges a node's updates as it keys them, and draws with
// any other change record the node's content, so sorting every id to drop the
// second copy would do that work twice. When layout and draw lanes both name
// nodes in ascending id order, a linear in-place merge keeps siblings in
// document order instead of splitting them into separate waves. The structural
// parents are recorded again. A draw node's draws read state that changed: the
// scene records them around the child layers it keeps, or the whole
// node when its layer no longer fits it, even in a frame that composed
// or laid out other nodes. After a pointer pass every draw node is
// recorded whole, which collects its hits again.
fn add_draw_updates<R: Renderer>(surface: &mut RootSurface<R>, pointer_dirty: bool) {
    let draws = if pointer_dirty {
        NodeUpdate::Content
    } else {
        NodeUpdate::Draws
    };
    let updates = &mut surface.scene_updates;
    append_draw_updates(updates, &surface.scoped_draw_nodes, draws);
    updates.extend(
        surface
            .scoped_layer_property_nodes
            .iter()
            .map(|&id| (id, NodeUpdate::Layer)),
    );
    updates.extend(
        surface
            .structural_scene_nodes
            .iter()
            .map(|&id| (id, NodeUpdate::Content)),
    );
}

fn append_draw_updates(
    updates: &mut Vec<(NodeId, NodeUpdate)>,
    draw_nodes: &[NodeId],
    draws: NodeUpdate,
) {
    if draw_nodes.is_empty() {
        return;
    }
    if updates.is_empty() || !updates.is_sorted_by_key(|&(id, _)| id) || !draw_nodes.is_sorted() {
        updates.extend(draw_nodes.iter().map(|&id| (id, draws)));
        return;
    }
    merge_sorted_draw_updates(updates, draw_nodes, draws);
}

#[inline(never)]
fn merge_sorted_draw_updates(
    updates: &mut Vec<(NodeId, NodeUpdate)>,
    draw_nodes: &[NodeId],
    draws: NodeUpdate,
) {
    let layout_len = updates.len();
    let draw_len = draw_nodes.len();
    updates.resize(layout_len + draw_len, (NodeId(0), draws));
    let mut left = layout_len;
    let mut right = draw_len;
    let mut write = layout_len + draw_len;
    while left > 0 && right > 0 {
        write -= 1;
        if updates[left - 1].0 > draw_nodes[right - 1] {
            left -= 1;
            updates[write] = updates[left];
        } else {
            right -= 1;
            updates[write] = (draw_nodes[right], draws);
        }
    }
    while right > 0 {
        write -= 1;
        right -= 1;
        updates[write] = (draw_nodes[right], draws);
    }
}

struct SurfaceFrame {
    result: FrameUpdateResult,
    rebuilt: bool,
}

pub(crate) const IDLE_PREFETCH_MAX_PASSES: usize = 4;

impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    /// Turns semantics tracking on or off. A surface builds its semantics
    /// tree from the laid-out nodes when it is first asked for it, so turning
    /// tracking on lays out and draws nothing again. Turning it off drops the
    /// cached semantics trees.
    pub fn set_semantics_enabled(&mut self, enabled: bool) {
        if self.app.semantics_enabled == enabled {
            return;
        }
        self.app.semantics_enabled = enabled;
        self.app.semantics_snapshot_revision = self.app.semantics_snapshot_revision.wrapping_add(1);
        if !enabled {
            for surface in &mut self.surfaces {
                surface.semantics_tree = None;
            }
        }
    }

    /// Sets how the platform should vote the display's frame rate for this
    /// app. The default, [`FrameRatePreference::Auto`], mirrors Compose: the
    /// panel's fastest rate while frames are being produced, no preference
    /// when the scene is still.
    pub fn set_frame_rate_preference(&mut self, preference: FrameRatePreference) {
        self.surfaces[0].frame_rate_preference = preference;
    }

    /// The app's current display frame-rate preference. Read by platform
    /// backends each frame; the vote itself is applied by the backend that
    /// owns the native window.
    pub fn frame_rate_preference(&self) -> FrameRatePreference {
        self.surfaces[0].frame_rate_preference
    }

    pub(crate) fn process_frame(&mut self) -> FrameUpdateResult {
        let _app_context = self.app.app_context.enter_scope();
        self.process_frame_in_context(Composed::SKIPPED)
    }

    // Composition, the first phase of a frame: recomposes the invalid scopes.
    // Out of line: most frames compose nothing, and the update keeps only
    // the call.
    #[inline(never)]
    pub(crate) fn compose_phase(&mut self) -> Composed {
        let Some(root_key) = self.app.composition.root_key() else {
            return Composed::SKIPPED;
        };
        let recomposed = match self
            .app
            .composition
            .reconcile(root_key, &mut *self.app.content)
        {
            Ok(changed) => {
                log::trace!(target: "cranpose::input", "reconcile changed={changed}");
                if changed {
                    self.app.semantics_changed = true;
                    self.app.fps_monitor.record_recomposition();
                    if self.app.composition_tree_needs_layout() {
                        self.app.request_layout_pass();
                    }
                    request_render_invalidation();
                }
                changed
            }
            Err(NodeError::Missing { id }) => {
                log::debug!("Recomposition skipped: node {id} no longer exists");
                self.app.request_layout_pass();
                request_render_invalidation();
                false
            }
            Err(err) => {
                log::error!("recomposition failed: {err}");
                self.app.request_layout_pass();
                request_render_invalidation();
                false
            }
        };
        Composed {
            attempted: true,
            recomposed,
        }
    }

    pub(crate) fn process_frame_in_context(&mut self, composed: Composed) -> FrameUpdateResult {
        let mut stages = FrameStages::start(frame_stage_telemetry_threshold_ms().is_some());

        self.app.app_context.start_text_frame();
        #[cfg(feature = "installed-fonts")]
        self.apply_installed_fonts();
        self.sync_window_roots_in_context();
        let laid_out = self.lay_out(composed, &mut stages);

        self.run_dispatch_queues();
        self.update_modal_focus();
        self.reveal_new_focus();
        self.reveal_caret();

        stages.reached();

        self.app
            .app_context
            .clear_transient_scroll_motion_contexts();

        let result = self.run_render_phase_in_context(laid_out);
        stages.reached();
        log_frame_stage_telemetry(&stages);
        result
    }

    /// Whether a lazy list waits for [`Self::run_idle_prefetch`].
    pub fn has_idle_prefetch_work(&self) -> bool {
        self.app
            .app_context
            .enter(cranpose_ui::has_lazy_prefetch_requests)
    }

    /// Sets the time source [`Self::run_idle_prefetch`] reads: the costs of
    /// composing a lazy list item and of an idle prefetch pass, and the
    /// instant its deadline is checked against. It is the monotonic clock
    /// until set.
    pub fn set_idle_prefetch_clock(&self, now: fn() -> Instant) {
        self.app
            .app_context
            .enter(|| cranpose_ui::set_lazy_prefetch_clock(now));
    }

    /// Composes lazy list items that frames left beyond their viewports for
    /// later, in layout passes, at most four of them. A pass runs while
    /// `deadline`, an instant of the clock [`Self::set_idle_prefetch_clock`]
    /// sets, if any, still leaves room for the recent cost of one full pass
    /// and `frame_can_start`, asked before each pass, says the next frame
    /// cannot start yet. None runs while the next frame owes a measure or a
    /// layout, as a scroll leaves one ([`cranpose_ui::lazy_prefetch_pass_due`]).
    /// Call it while waiting for the next frame. Returns whether a pass ran.
    pub fn run_idle_prefetch(
        &mut self,
        deadline: Option<Instant>,
        mut frame_can_start: impl FnMut(&mut R) -> bool,
    ) -> bool {
        let _app_context = self.app.app_context.enter_scope();
        let mut passes = 0;
        while passes < IDLE_PREFETCH_MAX_PASSES
            && cranpose_ui::lazy_prefetch_pass_due()
            && deadline.is_none_or(|deadline| {
                cranpose_ui::lazy_prefetch_now() + cranpose_ui::lazy_prefetch_pass_cost()
                    <= deadline
            })
            && !frame_can_start(self.renderer())
        {
            cranpose_ui::with_lazy_prefetch_pass(|| {
                cranpose_ui::drain_lazy_prefetch_requests(cranpose_ui::schedule_measure_repass);
                self.run_layout_phase_in_context();
                cranpose_ui::warm_prefetched_slices(&mut self.app.composition.applier_mut());
            });
            passes += 1;
        }
        passes > 0
    }

    /// Gives every renderer the fonts installed since the last frame, before
    /// this frame lays text out. Returns whether any newly installed fonts
    /// were applied.
    #[cfg(feature = "installed-fonts")]
    pub(super) fn apply_installed_fonts(&mut self) -> bool {
        let generation = cranpose_render_common::installed_fonts::installed_font_generation();
        if generation == self.app.installed_fonts {
            return false;
        }
        self.app.installed_fonts = generation;
        for surface in &mut self.surfaces {
            surface
                .renderer
                .apply_installed_fonts(&self.app.app_context);
        }
        true
    }

    fn run_dispatch_queues(&mut self) {
        if self.app.app_context.has_pending_pointer_repasses() {
            self.clear_dispatch_flags(DispatchInvalidationKind::Pointer);
        }
        if self.app.app_context.has_pending_focus_invalidations() {
            self.clear_dispatch_flags(DispatchInvalidationKind::Focus);
        }
        self.app.flush_semantics_invalidations();
    }

    /// Clears the `kind` flag of the nodes its queue holds. Out of line: a
    /// frame checks the queues and seldom finds work in them, so the frame's
    /// own code stays small.
    #[inline(never)]
    fn clear_dispatch_flags(&mut self, kind: DispatchInvalidationKind) {
        let mut applier = self.app.composition.applier_mut();
        let clear = |node_id| match clear_dispatch_invalidation(&mut applier, node_id, kind) {
            Ok(true) => log::trace!("Cleared the {kind:?} flag of node #{node_id}"),
            Ok(false) => {}
            Err(err) => {
                log::debug!("Could not clear the {kind:?} flag of node #{node_id}: {err}");
            }
        };
        match kind {
            DispatchInvalidationKind::Pointer => process_pointer_repasses(clear),
            DispatchInvalidationKind::Focus => process_focus_invalidations(clear),
        }
    }

    fn take_structural_change_parents(&mut self) {
        self.pending_dirty_nodes.clear();
        if cranpose_core::DIAGNOSTICS.disable_structural_dirt.is_set() {
            return;
        }
        if self.app.composition.root().is_none() {
            return;
        }
        self.app
            .composition
            .applier_mut()
            .take_structural_change_parents_into(&mut self.pending_dirty_nodes);
        // A child's z index orders it among its siblings, in its parent's
        // layer: the parent changed as a child list does.
        let reordered = self.pending_dirty_nodes.len();
        self.app
            .app_context
            .append_z_order_changes(&mut self.pending_dirty_nodes);
        if self.pending_dirty_nodes.len() > reordered {
            self.reordered_children_to_parents(reordered);
        }
    }

    /// Replaces each child from `from` on in the pending dirty nodes, whose z
    /// index changed, with its parent. Out of line, as z indexes seldom
    /// change.
    #[inline(never)]
    fn reordered_children_to_parents(&mut self, from: usize) {
        let mut applier = self.app.composition.applier_mut();
        for node in &mut self.pending_dirty_nodes[from..] {
            if let Some(parent) = applier.get_mut(*node).ok().and_then(|child| child.parent()) {
                *node = parent;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn run_render_phase(&mut self) -> FrameUpdateResult {
        let _app_context = self.app.app_context.enter_scope();
        let laid_out = self.lay_out(Composed::SKIPPED, &mut FrameStages::start(false));
        self.run_render_phase_in_context(laid_out)
    }

    // Render, the last phase: draws what layout placed.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a phase takes the token of the phase before it, which only that phase makes"
    )]
    fn run_render_phase_in_context(&mut self, laid_out: LaidOut) -> FrameUpdateResult {
        let inspector_revision = if self.app.inspector.is_some()
            && self
                .surfaces
                .iter()
                .any(|surface| surface.inspector.state.open)
        {
            self.semantics_snapshot_revision()
        } else {
            0
        };
        let context = &self.app.app_context;
        context.tick_cursor_blink();
        let render_dirty = context.take_render_invalidation();
        let pointer_dirty = context.take_pointer_invalidation();
        context.take_focus_invalidation();
        for surface in &mut self.surfaces {
            surface.scoped_draw_nodes.clear();
            surface.scoped_layer_property_nodes.clear();
            surface.structural_scene_nodes.clear();
        }
        self.app
            .app_context
            .take_draw_repass_nodes_into(&mut self.pending_dirty_nodes);
        route_nodes_by_surface(
            &mut self.app,
            &mut self.surfaces,
            &self.pending_dirty_nodes,
            SurfaceDirtyLane::Draw,
            &mut self.routing_scratch,
        );
        self.app
            .app_context
            .take_layer_property_repass_nodes_into(&mut self.pending_lane_nodes);
        route_nodes_by_surface(
            &mut self.app,
            &mut self.surfaces,
            &self.pending_lane_nodes,
            SurfaceDirtyLane::LayerProperties,
            &mut self.routing_scratch,
        );
        self.take_structural_change_parents();
        route_nodes_by_surface(
            &mut self.app,
            &mut self.surfaces,
            &self.pending_dirty_nodes,
            SurfaceDirtyLane::Structural,
            &mut self.routing_scratch,
        );
        self.pending_dirty_nodes.clear();
        self.pending_lane_nodes.clear();
        let _ = self.app.app_context.has_focused_field();
        let attributed = self.surfaces.iter().any(RootSurface::has_dirty_nodes);
        let frame = FrameDirt {
            render_dirty,
            pointer_dirty,
            attributed,
            recomposed_this_frame: laid_out.recomposed,
        };

        let mut result = FrameUpdateResult::default();
        for surface in &mut self.surfaces {
            let mut frame = render_surface(&mut self.app, surface, frame);
            if let Some(refresh) = self.refresh_inspector {
                frame.result.visual_changed |= refresh(&mut self.app, surface, inspector_revision);
            }
            surface.last_update = frame.result;
            surface.frame_owed |= frame.result.visual_changed;
            result.visual_changed |= frame.result.visual_changed;
            result.structure_changed |= frame.result.structure_changed;
            result.content_redrawn |= frame.rebuilt;
        }
        self.retire_draw_observations();
        result.content_moved = std::mem::take(&mut self.app.content_moved);
        result
    }
}

fn render_surface<R>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    frame: FrameDirt,
) -> SurfaceFrame
where
    R: Renderer,
    R::Error: Debug,
{
    surface.begin_frame(app.last_frame_time_nanos);
    let draw_repass_pending = !surface.scoped_draw_nodes.is_empty();
    if draw_repass_pending && surface.layout_tree.is_some() {
        refresh_layout_tree_draws(app, surface);
    }
    let scene_dirty = surface.scene_dirty;
    let dirt = SurfaceDirt::classify(surface, frame, scene_dirty, draw_repass_pending);

    if !dirt.needs_scene_rebuild {
        return keep_surface_scene(app, surface, (frame, scene_dirty), dirt);
    }

    surface.scene_dirty = false;
    app.fps_monitor.set_suppress_next_frame(false);
    let structure_changed = !dirt.render_only_dirty && !dirt.use_visual_update();
    rebuild_surface_scene(app, surface, frame, scene_dirty, dirt);
    if let Some(draw) = surface.dev_overlay.draw {
        draw(app, surface);
    }
    surface.scene_updates.clear();
    SurfaceFrame {
        result: FrameUpdateResult {
            visual_changed: true,
            structure_changed,
            ..FrameUpdateResult::default()
        },
        rebuilt: true,
    }
}

// Keeps the surface's scene for a frame that changed none of it. Out of
// line: a frame that draws something rebuilds the scene.
#[inline(never)]
fn keep_surface_scene<R>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    (frame, scene_dirty): (FrameDirt, bool),
    dirt: SurfaceDirt,
) -> SurfaceFrame
where
    R: Renderer,
    R::Error: Debug,
{
    dirt.log(
        surface,
        frame,
        scene_dirty,
        if dirt.render_only_dirty {
            "present-retained"
        } else {
            "skip"
        },
    );
    let draw_overlay = surface.dev_overlay.draw;
    let overlay_idle_due = draw_overlay.is_some() && surface.dev_overlay.idle_refresh_due(app);
    if (dirt.render_only_dirty || overlay_idle_due)
        && let Some(draw) = draw_overlay
    {
        draw(app, surface);
    }
    if dirt.render_only_dirty {
        app.fps_monitor.set_suppress_next_frame(false);
    } else if overlay_idle_due {
        app.fps_monitor.set_suppress_next_frame(true);
    }
    SurfaceFrame {
        result: FrameUpdateResult {
            visual_changed: dirt.render_only_dirty || overlay_idle_due,
            ..FrameUpdateResult::default()
        },
        rebuilt: false,
    }
}

fn rebuild_surface_scene<R>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    frame: FrameDirt,
    scene_dirty: bool,
    dirt: SurfaceDirt,
) where
    R: Renderer,
    R::Error: Debug,
{
    let viewport_size = surface.viewport_size();
    let Some(root) = surface.root_node(app) else {
        surface.renderer.scene_mut().clear();
        surface.scene_records = SceneRecords::Owed;
        return;
    };
    let mut applier = app.composition.applier_mut();
    dirt.log(surface, frame, scene_dirty, dirt.rebuild_path());
    let rebuild_result = if dirt.use_visual_update() {
        // Nothing was composed or laid out: the partial nodes are the draw
        // lane's, whose draws read state that changed.
        surface.renderer.update_visual_scene_from_applier(
            &mut applier,
            root,
            viewport_size,
            &surface.scene_updates,
        )
    } else if dirt.use_partial_update() {
        surface.renderer.update_scene_from_applier(
            &mut applier,
            root,
            viewport_size,
            &surface.scene_updates,
        )
    } else {
        surface
            .renderer
            .rebuild_scene_from_applier(&mut applier, root, viewport_size)
    };
    surface.scene_records = match rebuild_result {
        Ok(()) => SceneRecords::Held,
        Err(err) => {
            log::error!("renderer rebuild failed: {err:?}");
            surface.renderer.scene_mut().clear();
            SceneRecords::Owed
        }
    };
}

// Brings the boxes of `surface.scoped_draw_nodes` in the surface's layout tree
// up to date. Out of line: a surface that keeps no layout tree, such as a
// framebuffer's, does none of it.
#[inline(never)]
fn refresh_layout_tree_draws<R: Renderer>(app: &mut ShellApp, surface: &mut RootSurface<R>) {
    let Some(layout_tree) = surface.layout_tree.as_mut() else {
        return;
    };
    let dirty_nodes = &mut surface.scoped_draw_nodes;
    dirty_nodes.sort_unstable();
    dirty_nodes.dedup();
    let dirty_set: HashSet<NodeId> = dirty_nodes.iter().copied().collect();
    let applier = app.composition.applier_handle();
    let refresh_scope = build_draw_refresh_scope(&mut applier.borrow(), &dirty_set);
    refresh_layout_box_data(&applier, layout_tree.root_mut(), &refresh_scope, &dirty_set);
}

fn clear_dispatch_invalidation(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    invalidation: DispatchInvalidationKind,
) -> Result<bool, NodeError> {
    match invalidation {
        DispatchInvalidationKind::Pointer => {
            match applier.with_node::<LayoutNode, _>(node_id, |node| {
                let needs_pointer_pass = node.needs_pointer_pass();
                if needs_pointer_pass {
                    node.clear_needs_pointer_pass();
                }
                needs_pointer_pass
            }) {
                Ok(cleared) => Ok(cleared),
                Err(NodeError::TypeMismatch { .. }) => applier
                    .with_node::<SubcomposeLayoutNode, _>(node_id, |node| {
                        let needs_pointer_pass = node.needs_pointer_pass();
                        if needs_pointer_pass {
                            node.clear_needs_pointer_pass();
                        }
                        needs_pointer_pass
                    }),
                Err(err) => Err(err),
            }
        }
        DispatchInvalidationKind::Focus => {
            match applier.with_node::<LayoutNode, _>(node_id, |node| {
                let needs_focus_sync = node.needs_focus_sync();
                if needs_focus_sync {
                    node.clear_needs_focus_sync();
                }
                needs_focus_sync
            }) {
                Ok(cleared) => Ok(cleared),
                Err(NodeError::TypeMismatch { .. }) => applier
                    .with_node::<SubcomposeLayoutNode, _>(node_id, |node| {
                        let needs_focus_sync = node.needs_focus_sync();
                        if needs_focus_sync {
                            node.clear_needs_focus_sync();
                        }
                        needs_focus_sync
                    }),
                Err(err) => Err(err),
            }
        }
    }
}

pub(crate) fn build_draw_refresh_scope(
    applier: &mut MemoryApplier,
    dirty_nodes: &HashSet<NodeId>,
) -> HashSet<NodeId> {
    let mut refresh_scope =
        HashSet::with_capacity_and_hasher(dirty_nodes.len(), Default::default());
    for &dirty_node in dirty_nodes {
        let mut current = Some(dirty_node);
        while let Some(node_id) = current {
            if !refresh_scope.insert(node_id) {
                break;
            }
            current = applier.get_mut(node_id).ok().and_then(|node| node.parent());
        }
    }
    refresh_scope
}

fn refresh_layout_box_data(
    applier: &ApplierHandle<MemoryApplier>,
    layout: &mut LayoutBox,
    refresh_scope: &HashSet<NodeId>,
    dirty_nodes: &HashSet<NodeId>,
) {
    if !refresh_scope.contains(&layout.node_id) {
        return;
    }

    if dirty_nodes.contains(&layout.node_id) {
        let mut tree = applier.borrow();
        let found = tree
            .with_node::<LayoutNode, _>(layout.node_id, |node| node.clear_needs_redraw())
            .or_else(|_| {
                tree.with_node::<SubcomposeLayoutNode, _>(layout.node_id, |node| {
                    node.clear_needs_redraw();
                })
            });
        drop(tree);
        if found.is_ok() {
            layout.node_data.refresh(applier, layout.node_id);
        }
    }

    for child in &mut layout.children {
        refresh_layout_box_data(applier, child, refresh_scope, dirty_nodes);
    }
}
