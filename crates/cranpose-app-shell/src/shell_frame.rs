use super::*;

mod dev_overlay;
mod draw_observations;
mod frame_telemetry;
mod layout_phase;
mod trim;
pub(crate) use dev_overlay::{DevOverlay, draw_dev_overlay};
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

struct SurfaceDirt {
    draw_dirty_nodes: Vec<NodeId>,
    layer_property_nodes: Vec<NodeId>,
    layout_dirty_nodes: Vec<NodeId>,
    moved_nodes: Vec<NodeId>,
    structural_parents: Vec<NodeId>,
    // What the scene updates in place, the shell's lists in one: kept from
    // frame to frame for its capacity.
    scene_updates: Vec<(NodeId, NodeUpdate)>,
    draw_repass_pending: bool,
    render_only_dirty: bool,
    visual_only_partial_dirty: bool,
    full_scene_dirty: bool,
    needs_scene_rebuild: bool,
}

struct ScopedVisualNodes {
    draw: Vec<NodeId>,
    layers: Vec<NodeId>,
}

/// The nodes a surface's layout lanes hold: laid out again, and only moved.
struct ScopedLayoutNodes {
    reshaped: Vec<NodeId>,
    moved: Vec<NodeId>,
}

fn any_nodes(lists: &[&[NodeId]]) -> bool {
    lists.iter().any(|nodes| !nodes.is_empty())
}

impl SurfaceDirt {
    fn classify(
        frame: &FrameDirt,
        scene_dirty: bool,
        draw_repass_pending: bool,
        visual_nodes: ScopedVisualNodes,
        layout: ScopedLayoutNodes,
        structural_parents: Vec<NodeId>,
        scene_updates: Vec<(NodeId, NodeUpdate)>,
    ) -> Self {
        let ScopedVisualNodes {
            draw: draw_dirty_nodes,
            layers: layer_property_nodes,
        } = visual_nodes;
        let ScopedLayoutNodes {
            reshaped: layout_dirty_nodes,
            moved: moved_nodes,
        } = layout;
        let structural_dirty = !structural_parents.is_empty();

        // Moved nodes are not part of the partial list: the scene moves them.
        let layout_changed = !layout_dirty_nodes.is_empty() || !moved_nodes.is_empty();
        let partial_scene_dirty = any_nodes(&[
            &draw_dirty_nodes,
            &layout_dirty_nodes,
            &moved_nodes,
            &structural_parents,
        ]);
        let render_only_dirty = frame.render_dirty
            && !frame.attributed
            && !partial_scene_dirty
            && layer_property_nodes.is_empty()
            && !draw_repass_pending
            && !structural_dirty;
        let visual_only_partial_dirty = (!draw_dirty_nodes.is_empty()
            || !layer_property_nodes.is_empty())
            && !layout_changed
            && !frame.pointer_dirty
            && !frame.recomposed_this_frame
            && !structural_dirty;
        let scoped_scene_dirty = scene_dirty && layout_changed;
        let full_scene_dirty = scene_dirty && !scoped_scene_dirty && !visual_only_partial_dirty;
        // A scoped scene change always has nodes, so `partial_scene_dirty`
        // covers it.
        let needs_scene_rebuild = full_scene_dirty
            || partial_scene_dirty
            || !layer_property_nodes.is_empty()
            || draw_repass_pending
            || structural_dirty;
        let mut dirt = Self {
            draw_dirty_nodes,
            layer_property_nodes,
            layout_dirty_nodes,
            moved_nodes,
            structural_parents,
            scene_updates,
            draw_repass_pending,
            render_only_dirty,
            visual_only_partial_dirty,
            full_scene_dirty,
            needs_scene_rebuild,
        };
        dirt.fill_scene_updates(frame.pointer_dirty);
        dirt
    }

    // A node in two of the lists stays in both: the scene merges a node's
    // updates as it keys them, and draws with any other change record the
    // node's content, so sorting every id to drop the second copy would do
    // that work twice. The laid out nodes and the structural parents are
    // recorded again. A draw node's draws read state that changed: the
    // scene records them around the child layers it keeps, or the whole
    // node when its layer no longer fits it, even in a frame that composed
    // or laid out other nodes. After a pointer pass every draw node is
    // recorded whole, which collects its hits again.
    fn fill_scene_updates(&mut self, pointer_dirty: bool) {
        let draws = if pointer_dirty {
            NodeUpdate::Content
        } else {
            NodeUpdate::Draws
        };
        let updates = &mut self.scene_updates;
        updates.clear();
        updates.extend(self.moved_nodes.iter().map(|&id| (id, NodeUpdate::Moved)));
        updates.extend(
            self.layer_property_nodes
                .iter()
                .map(|&id| (id, NodeUpdate::Layer)),
        );
        updates.extend(self.draw_dirty_nodes.iter().map(|&id| (id, draws)));
        let recorded = self
            .layout_dirty_nodes
            .iter()
            .chain(&self.structural_parents);
        updates.extend(recorded.map(|&id| (id, NodeUpdate::Content)));
    }

    fn use_partial_update(&self) -> bool {
        any_nodes(&[
            &self.draw_dirty_nodes,
            &self.layer_property_nodes,
            &self.layout_dirty_nodes,
            &self.moved_nodes,
            &self.structural_parents,
        ]) && !self.render_only_dirty
            && !self.full_scene_dirty
    }

    fn use_visual_update(&self) -> bool {
        self.use_partial_update() && self.visual_only_partial_dirty
    }

    fn rebuild_path(&self) -> &'static str {
        if self.use_visual_update() {
            "visual-update"
        } else if self.use_partial_update() {
            "update"
        } else {
            "rebuild"
        }
    }

    fn log(&self, frame: &FrameDirt, scene_dirty: bool, path: &str) {
        log_render_phase_dirty_diagnostics(RenderPhaseDirtyDiagnostics {
            render_dirty: frame.render_dirty,
            pointer_dirty: frame.pointer_dirty,
            scene_dirty,
            draw_repass_pending: self.draw_repass_pending,
            draw_dirty_nodes: self.draw_dirty_nodes.len(),
            layer_property_nodes: self.layer_property_nodes.len(),
            layout_dirty_nodes: self.layout_dirty_nodes.len(),
            moved_nodes: self.moved_nodes.len(),
            structural_dirty_nodes: self.structural_parents.len(),
            scene_updates: self.scene_updates.len(),
            dirty_node_ids: render_phase_dirty_diagnostics_enabled().then(|| {
                format!(
                    "draw={:?} layers={:?} layout={:?} moved={:?} structural={:?} updates={:?}",
                    self.draw_dirty_nodes,
                    self.layer_property_nodes,
                    self.layout_dirty_nodes,
                    self.moved_nodes,
                    self.structural_parents,
                    self.scene_updates,
                )
            }),
            render_only_dirty: self.render_only_dirty,
            recomposed_this_frame: frame.recomposed_this_frame,
            path,
        });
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
    /// this frame lays text out.
    #[cfg(feature = "installed-fonts")]
    fn apply_installed_fonts(&mut self) {
        let generation = cranpose_render_common::installed_fonts::installed_font_generation();
        if generation == self.app.installed_fonts {
            return;
        }
        self.app.installed_fonts = generation;
        for surface in &mut self.surfaces {
            surface
                .renderer
                .apply_installed_fonts(&self.app.app_context);
        }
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
        let inspector_revision = if self.app.inspector_projector.is_some()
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
            self.pending_dirty_nodes.iter().copied(),
            SurfaceDirtyLane::Draw,
            &mut self.routing_scratch,
        );
        self.app
            .app_context
            .take_layer_property_repass_nodes_into(&mut self.pending_lane_nodes);
        route_nodes_by_surface(
            &mut self.app,
            &mut self.surfaces,
            self.pending_lane_nodes.iter().copied(),
            SurfaceDirtyLane::LayerProperties,
            &mut self.routing_scratch,
        );
        self.take_structural_change_parents();
        route_nodes_by_surface(
            &mut self.app,
            &mut self.surfaces,
            self.pending_dirty_nodes.iter().copied(),
            SurfaceDirtyLane::Structural,
            &mut self.routing_scratch,
        );
        self.pending_dirty_nodes.clear();
        self.pending_lane_nodes.clear();
        let _ = self.app.app_context.has_focused_field();
        let attributed = self.surfaces.iter().any(|surface| {
            !surface.scoped_draw_nodes.is_empty()
                || !surface.scoped_layer_property_nodes.is_empty()
                || !surface.structural_scene_nodes.is_empty()
                || !surface.scoped_layout_scene_nodes.is_empty()
                || !surface.scoped_moved_scene_nodes.is_empty()
        });
        let frame = FrameDirt {
            render_dirty,
            pointer_dirty,
            attributed,
            recomposed_this_frame: laid_out.recomposed,
        };

        let mut result = FrameUpdateResult::default();
        for surface in &mut self.surfaces {
            let mut frame = render_surface(&mut self.app, surface, &frame);
            frame.result.visual_changed |=
                inspector::refresh(&mut self.app, surface, inspector_revision);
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
    frame: &FrameDirt,
) -> SurfaceFrame
where
    R: Renderer,
    R::Error: Debug,
{
    surface.begin_frame();
    let draw_dirty_nodes = std::mem::take(&mut surface.scoped_draw_nodes);
    let layer_property_nodes = std::mem::take(&mut surface.scoped_layer_property_nodes);
    let structural_parents = std::mem::take(&mut surface.structural_scene_nodes);
    let draw_repass_pending = !draw_dirty_nodes.is_empty();
    let draw_dirty_nodes = refresh_draw_nodes(app, surface, draw_dirty_nodes);
    let layout = ScopedLayoutNodes {
        reshaped: std::mem::take(&mut surface.scoped_layout_scene_nodes),
        moved: std::mem::take(&mut surface.scoped_moved_scene_nodes),
    };
    let scene_updates = std::mem::take(&mut surface.scene_updates);
    let scene_dirty = surface.scene_dirty;
    let mut dirt = SurfaceDirt::classify(
        frame,
        scene_dirty,
        draw_repass_pending,
        ScopedVisualNodes {
            draw: draw_dirty_nodes,
            layers: layer_property_nodes,
        },
        layout,
        structural_parents,
        scene_updates,
    );

    if !dirt.needs_scene_rebuild {
        return keep_surface_scene(app, surface, (frame, scene_dirty), dirt);
    }

    surface.scene_dirty = false;
    app.fps_monitor.set_suppress_next_frame(false);
    let structure_changed = !dirt.render_only_dirty && !dirt.use_visual_update();
    rebuild_surface_scene(app, surface, frame, scene_dirty, &dirt);
    if dev_overlay_belongs_on(surface.id, app.dev_options.fps_counter) {
        draw_dev_overlay(app, surface);
    }
    dirt.layout_dirty_nodes.clear();
    dirt.moved_nodes.clear();
    surface.scoped_moved_scene_nodes = dirt.moved_nodes;
    surface.scoped_draw_nodes = dirt.draw_dirty_nodes;
    surface.scoped_layer_property_nodes = dirt.layer_property_nodes;
    surface.structural_scene_nodes = dirt.structural_parents;
    surface.scene_updates = dirt.scene_updates;
    surface.scoped_layout_scene_nodes = dirt.layout_dirty_nodes;
    SurfaceFrame {
        result: FrameUpdateResult {
            visual_changed: true,
            structure_changed,
            ..FrameUpdateResult::default()
        },
        rebuilt: true,
    }
}

// Keeps the surface's scene for a frame that changed none of it, and hands
// the frame's dirty lists back to the surface for the next frame. Out of
// line: a frame that draws something rebuilds the scene.
#[inline(never)]
fn keep_surface_scene<R>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    (frame, scene_dirty): (&FrameDirt, bool),
    dirt: SurfaceDirt,
) -> SurfaceFrame
where
    R: Renderer,
    R::Error: Debug,
{
    dirt.log(
        frame,
        scene_dirty,
        if dirt.render_only_dirty {
            "present-retained"
        } else {
            "skip"
        },
    );
    surface.scoped_layout_scene_nodes = dirt.layout_dirty_nodes;
    surface.scoped_moved_scene_nodes = dirt.moved_nodes;
    surface.scoped_draw_nodes = dirt.draw_dirty_nodes;
    surface.scoped_layer_property_nodes = dirt.layer_property_nodes;
    surface.structural_scene_nodes = dirt.structural_parents;
    surface.scene_updates = dirt.scene_updates;
    let overlay_on_surface = dev_overlay_belongs_on(surface.id, app.dev_options.fps_counter);
    let overlay_idle_due = overlay_on_surface && surface.dev_overlay.idle_refresh_due(app);
    if (dirt.render_only_dirty || overlay_idle_due) && overlay_on_surface {
        draw_dev_overlay(app, surface);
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
    frame: &FrameDirt,
    scene_dirty: bool,
    dirt: &SurfaceDirt,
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
    app.app_context.collect_stale_modifier_slices(&mut applier);
    dirt.log(frame, scene_dirty, dirt.rebuild_path());
    let rebuild_result = if dirt.use_visual_update() {
        // Nothing was composed or laid out: the partial nodes are the draw
        // lane's, whose draws read state that changed.
        surface.renderer.update_visual_scene_from_applier(
            &mut applier,
            root,
            viewport_size,
            &dirt.scene_updates,
        )
    } else if dirt.use_partial_update() {
        surface.renderer.update_scene_from_applier(
            &mut applier,
            root,
            viewport_size,
            &dirt.scene_updates,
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

fn dev_overlay_belongs_on(id: RootId, fps_counter: bool) -> bool {
    fps_counter && matches!(id, RootId::Primary)
}

fn refresh_draw_nodes<R: Renderer>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    dirty_nodes: Vec<NodeId>,
) -> Vec<NodeId> {
    if dirty_nodes.is_empty() || surface.layout_tree.is_none() {
        return dirty_nodes;
    }
    refresh_layout_tree_draws(app, surface, dirty_nodes)
}

// Brings the boxes of `dirty_nodes` in the surface's layout tree up to date.
// Out of line: a surface that keeps no layout tree, such as a framebuffer's,
// does none of it.
#[inline(never)]
fn refresh_layout_tree_draws<R: Renderer>(
    app: &mut ShellApp,
    surface: &mut RootSurface<R>,
    mut dirty_nodes: Vec<NodeId>,
) -> Vec<NodeId> {
    let Some(layout_tree) = surface.layout_tree.as_mut() else {
        return dirty_nodes;
    };
    dirty_nodes.sort_unstable();
    dirty_nodes.dedup();
    let dirty_set: HashSet<NodeId> = dirty_nodes.iter().copied().collect();
    let mut applier = app.composition.applier_mut();
    let refresh_scope = build_draw_refresh_scope(&mut applier, &dirty_set);
    refresh_layout_box_data(
        &mut applier,
        layout_tree.root_mut(),
        &refresh_scope,
        &dirty_set,
    );
    dirty_nodes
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
    applier: &mut MemoryApplier,
    layout: &mut LayoutBox,
    refresh_scope: &HashSet<NodeId>,
    dirty_nodes: &HashSet<NodeId>,
) {
    if !refresh_scope.contains(&layout.node_id) {
        return;
    }

    if dirty_nodes.contains(&layout.node_id) {
        let found = applier
            .with_node::<LayoutNode, _>(layout.node_id, |node| node.clear_needs_redraw())
            .or_else(|_| {
                applier.with_node::<SubcomposeLayoutNode, _>(layout.node_id, |node| {
                    node.clear_needs_redraw();
                })
            });
        if found.is_ok() {
            layout.node_data.refresh(applier, layout.node_id);
        }
    }

    for child in &mut layout.children {
        refresh_layout_box_data(applier, child, refresh_scope, dirty_nodes);
    }
}

#[cfg(test)]
#[path = "tests/shell_frame_tests.rs"]
mod tests;
