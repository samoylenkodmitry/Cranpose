//! The frame's layout phase: lays out what composition left, then
//! recomposes the scopes the layout invalidated and lays those out.

use std::fmt::Debug;

use cranpose_core::{MemoryApplier, NodeError, NodeId};
use cranpose_render_common::Renderer;
use cranpose_ui::{
    LayoutNode, MeasureLayoutOptions, SubcomposeLayoutNode, request_render_invalidation,
};

use super::{Composed, FrameStages, LaidOut, dirty_routing::route_geometry_scene_nodes};
use crate::{AppShell, surface::SceneRecords};

// Fills the empty `nodes` with those waiting for a layout repass, sorted, then
// the others waiting for a measure repass, sorted: they stay waiting.
fn pending_repass_nodes(context: &cranpose_ui::AppContext, nodes: &mut Vec<NodeId>) {
    if context.has_pending_layout_repasses() {
        context.pending_layout_repass_nodes_into(nodes);
    }
    if context.has_pending_measure_repasses() {
        let layout = nodes.len();
        context.pending_measure_repass_nodes_into(nodes);
        let mut kept = layout;
        for read in layout..nodes.len() {
            let node = nodes[read];
            if !nodes[..layout].contains(&node) {
                nodes[kept] = node;
                kept += 1;
            }
        }
        nodes.truncate(kept);
    }
}

fn mark_root_for_layout(applier: &mut MemoryApplier, root: NodeId) {
    match applier.with_node::<LayoutNode, _>(root, |node| {
        node.mark_needs_measure();
        node.mark_needs_layout();
    }) {
        Ok(()) | Err(NodeError::Missing { .. }) => {}
        Err(NodeError::TypeMismatch { .. }) => {
            let _ = applier.with_node::<SubcomposeLayoutNode, _>(root, |node| {
                node.mark_needs_measure();
                node.mark_needs_layout_flag();
            });
        }
        Err(_) => {}
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    #[cfg(test)]
    pub(crate) fn run_layout_phase(&mut self) {
        let _app_context = self.app.app_context.enter_scope();
        self.run_layout_phase_in_context();
    }

    // Lays out what asks for it. A pass can change what a node it did not
    // measure had read: one more pass measures those nodes in this frame, and
    // what that one leaves waits for the next frame.
    pub(crate) fn run_layout_phase_in_context(&mut self) {
        for _ in 0..2 {
            self.run_layout_pass_in_context();
            if !self.app.app_context.take_measure_outran() {
                break;
            }
        }
    }

    fn run_layout_pass_in_context(&mut self) {
        let context = &self.app.app_context;
        let has_scoped_repasses =
            context.has_pending_layout_repasses() || context.has_pending_measure_repasses();
        self.pending_lane_nodes.clear();
        if has_scoped_repasses {
            pending_repass_nodes(context, &mut self.pending_lane_nodes);
        }
        let global_layout_invalidation = context.take_layout_invalidation();
        let force_layout_pass = self.app.force_layout_pass;

        if global_layout_invalidation {
            cranpose_ui::layout::invalidate_all_layout_caches();
            if let Some(root) = self.app.composition.root() {
                mark_root_for_layout(&mut self.app.composition.applier_mut(), root);
            }
            self.app.request_forced_layout_pass();
        } else if has_scoped_repasses {
            self.app.request_layout_pass();
        }

        if !self.app.layout_requested {
            return;
        }

        match self.app.composition.root() {
            Some(root) => self.lay_out_tree(
                root,
                has_scoped_repasses,
                global_layout_invalidation || force_layout_pass,
            ),
            None => self.reset_layout_snapshots(),
        }
    }

    // Lays out the tree of `root`: whole when `global`, else what asked for
    // a layout. Out of line in a page: a phase that finds nothing to lay out
    // ends before this.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn lay_out_tree(&mut self, root: NodeId, has_scoped_repasses: bool, global: bool) {
        let viewport_size = self.surfaces[0].viewport_size();
        // Content that a measure composes, as `BoxWithConstraints` composes
        // its content, composes across frames on the frame's budget.
        let _layout_budget = self.app.composition.open_layout_budget();
        let handle = self.app.composition.runtime_handle();
        let applier_handle = self.app.composition.applier_handle();
        {
            let mut applier = applier_handle.borrow();
            applier.set_runtime_handle(handle);

            let tree_needs_layout_check = cranpose_ui::tree_needs_layout(&mut *applier, root)
                .unwrap_or_else(|err| {
                    log::warn!("Cannot check layout dirty status for root #{root}: {err}");
                    true
                });
            let needs_layout =
                self.app.force_layout_pass || has_scoped_repasses || tree_needs_layout_check;
            self.app.layout_requested = false;
            self.app.force_layout_pass = false;

            if !needs_layout {
                log::trace!("Skipping layout: tree is clean");
                applier.clear_runtime_handle();
                return;
            }
        }

        let suppress_geometry = self
            .surfaces
            .iter()
            .all(|surface| surface.scene_records == SceneRecords::Owed);
        let geometry_guard =
            suppress_geometry.then(|| self.app.app_context.suppress_geometry_scene_notes());
        let measured = cranpose_ui::measure_layout_with_options(
            &applier_handle,
            root,
            viewport_size,
            MeasureLayoutOptions {
                collect_semantics: false,
                build_layout_tree: false,
            },
        );
        let suppressed_noted = geometry_guard.map(cranpose_ui::GeometrySceneNotesGuard::finish);
        applier_handle.borrow().clear_runtime_handle();
        match measured {
            Ok(_measurements) => {
                self.forget_frame_snapshots();
                self.record_layout_scene_nodes(global, has_scoped_repasses, suppressed_noted);
            }
            Err(err) => {
                log::error!("failed to compute layout: {err}");
                self.reset_layout_snapshots();
            }
        }
    }

    fn forget_frame_snapshots(&mut self) {
        self.app.semantics_snapshot_revision = self.app.semantics_snapshot_revision.wrapping_add(1);
        for surface in &mut self.surfaces {
            surface.forget_snapshots();
        }
    }

    fn reset_layout_snapshots(&mut self) {
        self.forget_frame_snapshots();
        for surface in &mut self.surfaces {
            surface.invalidate_scene_root(surface.root_node(&self.app));
        }
        let _ = cranpose_ui::take_geometry_scene_nodes();
        self.app.layout_requested = false;
        self.app.force_layout_pass = false;
    }

    fn record_layout_scene_nodes(
        &mut self,
        global: bool,
        has_scoped_repasses: bool,
        suppressed_noted: Option<bool>,
    ) {
        let mut geometry = cranpose_ui::GeometrySceneNodes::default();
        self.app
            .app_context
            .take_geometry_scene_nodes_into(&mut geometry);
        self.route_layout_changes(global, has_scoped_repasses, suppressed_noted, &geometry);
        geometry.recycle(&self.app.app_context);
    }

    fn route_layout_changes(
        &mut self,
        global: bool,
        has_scoped_repasses: bool,
        suppressed_noted: Option<bool>,
        geometry: &cranpose_ui::GeometrySceneNodes,
    ) {
        let noted = suppressed_noted.unwrap_or(false);
        self.app.content_moved |= noted || !geometry.is_empty();
        if global {
            for surface in &mut self.surfaces {
                surface.invalidate_scene_root(surface.root_node(&self.app));
            }
        }
        if suppressed_noted.is_some()
            && self
                .surfaces
                .iter()
                .all(|surface| surface.scene_records == SceneRecords::Owed)
        {
            if noted || !geometry.is_empty() || has_scoped_repasses {
                for surface in &mut self.surfaces {
                    if let Some(root) = surface.root_node(&self.app) {
                        surface.take_whole_scene_dirt(root);
                    }
                }
            }
            return;
        }
        // The scene updates the root of a global pass in place and keeps the
        // layers below it, so the nodes the pass reshaped or moved go to the
        // scene too: a padding that grew moves its node's children although
        // no child moved in its parent.
        let asked: &[NodeId] = match has_scoped_repasses && !global {
            true => &self.pending_lane_nodes,
            false => &[],
        };
        route_geometry_scene_nodes(
            &mut self.app,
            &mut self.surfaces,
            asked,
            geometry,
            &mut self.routing_scratch,
        );
    }

    // Layout, the second phase: lays out what composition left, then
    // recomposes the scopes the layout pass invalidated and lays those out.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "a phase takes the token of the phase before it, which only that phase makes"
    )]
    pub(super) fn lay_out(&mut self, composed: Composed, stages: &mut FrameStages) -> LaidOut {
        self.run_layout_phase_in_context();
        #[cfg(feature = "installed-fonts")]
        while self.apply_installed_fonts() {
            self.app.request_layout_pass();
            self.run_layout_phase_in_context();
        }
        stages.reached();
        let recomposed = composed.recomposed || self.run_post_layout_recomposition();
        // What the layout wrote reaches the draws that read it in this frame,
        // and nothing here lays out again.
        self.app.composition.runtime().run_waiting_ui_tasks();
        stages.reached();
        LaidOut { recomposed }
    }

    fn run_post_layout_recomposition(&mut self) -> bool {
        self.app.composition.should_recompose() && self.recompose_after_layout()
    }

    /// Recomposes the scopes the layout pass invalidated and lays out again
    /// what they changed. Out of line, as a layout pass seldom invalidates
    /// any.
    #[inline(never)]
    fn recompose_after_layout(&mut self) -> bool {
        let Some(root_key) = self.app.composition.root_key() else {
            return false;
        };

        match self
            .app
            .composition
            .reconcile(root_key, &mut *self.app.content)
        {
            Ok(changed) => {
                if !changed {
                    return false;
                }
                self.app.semantics_changed = true;
                self.app.fps_monitor.record_recomposition();
                self.sync_window_roots_in_context();
                if self.app.composition_tree_needs_layout() {
                    self.app.request_layout_pass();
                    self.run_layout_phase_in_context();
                }
                request_render_invalidation();
                true
            }
            Err(NodeError::Missing { id }) => {
                log::debug!("Post-layout recomposition skipped: node {id} no longer exists");
                self.app.request_layout_pass();
                request_render_invalidation();
                true
            }
            Err(err) => {
                log::error!("post-layout recomposition failed: {err}");
                self.app.request_layout_pass();
                request_render_invalidation();
                true
            }
        }
    }
}
