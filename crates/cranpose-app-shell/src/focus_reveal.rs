use cranpose_core::{ApplierHandle, MemoryApplier, NodeId};
use cranpose_render_common::{RenderScene, Renderer};
use cranpose_ui::{
    LayoutBox, RevealHost, ScrollRequest, SemanticsNode, axis_delta,
    layout::can_skip_scroll_reveal_from_applier, scroll_while_nearer,
};
use cranpose_ui_graphics::Rect;

use crate::AppShell;

impl<R: Renderer> AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    /// Reveals a screen reader's target without changing keyboard focus.
    ///
    /// Hidden, disabled, removed and modal-background targets are rejected.
    /// Returns whether a scroll action reports movement.
    pub fn accessibility_reveal(&mut self, node_id: NodeId) -> bool {
        let _app_context = self.app.app_context.enter_scope();
        self.reveal_node_in_context(node_id)
    }

    pub(crate) fn reveal_new_focus(&mut self) {
        let focused = self.app.app_context.active_focus_target();
        if focused == self.app.revealed_focus {
            return;
        }
        self.app.revealed_focus = focused;
        let Some(focused) = focused else { return };
        self.reveal_node_with(focused, true);
    }

    // Runs what a focused text field asked for. The code comes from the field,
    // so an app without a field does not carry it.
    pub(crate) fn reveal_caret(&mut self) {
        if let Some(reveal) = self.app.app_context.due_caret_reveal() {
            // The table of a borrowed shell holds no code that drops a shell,
            // which nothing here calls: 6 KB of an ESP32 image.
            let mut shell = self;
            reveal(&mut shell);
        }
    }

    fn reveal_node_in_context(&mut self, focused: NodeId) -> bool {
        self.reveal_node_with(focused, false)
    }

    /// Out of line: a frame checks for a newly focused node and seldom finds
    /// one, so the frame's own code stays small.
    #[inline(never)]
    fn reveal_node_with(&mut self, focused: NodeId, remeasure_containers: bool) -> bool {
        let mut revealed = false;
        for index in 0..self.surfaces.len() {
            let surface = &self.surfaces[index];
            if surface.layout_tree.is_none() && surface.semantics_tree.is_none() {
                self.app.flush_semantics_invalidations();
                if let Some(root) = surface.root_node(&self.app)
                    && can_skip_scroll_reveal_from_applier(
                        &self.app.composition.applier_handle(),
                        root,
                        focused,
                    )
                    .unwrap_or(false)
                {
                    continue;
                }
            }
            let ancestors = self.surfaces[index]
                .semantics_tree_for_input(&mut self.app)
                .and_then(|tree| scroll_ancestors(tree.root(), focused))
                .unwrap_or_default();
            // A node drawn on a mesh surface shows where its scene's camera
            // shows it. Its layout bounds, which the reveal reads, do not say
            // where that is: a scroll by them moves the page for nothing.
            if ancestors.is_empty()
                || self.surfaces[index]
                    .renderer
                    .scene()
                    .surface_window_bounds(focused)
                    .is_some()
            {
                continue;
            }
            if remeasure_containers {
                for &ancestor in &ancestors {
                    cranpose_ui::schedule_measure_repass(ancestor);
                }
                self.app.request_layout_pass();
                self.run_layout_phase_in_context();
            }
            for ancestor in ancestors {
                revealed |= self.reveal_within_container(index, focused, ancestor);
            }
        }
        revealed
    }

    fn reveal_within_container(&mut self, index: usize, focused: NodeId, ancestor: NodeId) -> bool {
        scroll_while_nearer(self, |shell| {
            let surface = &mut shell.surfaces[index];
            let tree = surface.layout_tree_in_context(&mut shell.app)?;
            let target = bounds_of(tree.root(), focused)?;
            let viewport = bounds_of(tree.root(), ancestor)?;
            let tree = surface.semantics_tree_for_input(&mut shell.app)?;
            scroll_request(semantics_of(tree.root(), ancestor)?, target, viewport)
        })
    }
}

impl<R: Renderer> RevealHost for AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    fn window_count(&self) -> usize {
        self.surfaces.len()
    }

    fn window(&self, index: usize) -> Option<(NodeId, f32)> {
        let surface = self.surfaces.get(index)?;
        Some((surface.root_node(&self.app)?, surface.viewport.1))
    }

    fn applier(&self) -> ApplierHandle<MemoryApplier> {
        self.app.composition.applier_handle()
    }

    fn lay_out(&mut self) {
        self.app.request_layout_pass();
        self.run_layout_phase_in_context();
    }
}

pub(crate) fn scroll_ancestors(node: &SemanticsNode, target: NodeId) -> Option<Vec<NodeId>> {
    if node.hidden || !node.enabled {
        return None;
    }
    if node.node_id == target {
        return Some(Vec::new());
    }
    let mut path = node
        .children
        .iter()
        .find_map(|node| scroll_ancestors(node, target))?;
    if node.details().scroll_by.is_some() {
        path.push(node.node_id);
    }
    Some(path)
}

pub(crate) fn semantics_of(node: &SemanticsNode, target: NodeId) -> Option<&SemanticsNode> {
    if node.node_id == target {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|node| semantics_of(node, target))
}

pub(crate) fn bounds_of(node: &LayoutBox, target: NodeId) -> Option<Rect> {
    if node.node_id == target {
        return Some(node.rect);
    }
    node.children
        .iter()
        .find_map(|node| bounds_of(node, target))
}

fn scroll_request(node: &SemanticsNode, target: Rect, viewport: Rect) -> Option<ScrollRequest> {
    let details = node.details();
    let action = details.scroll_by.clone()?;
    let dx = axis_delta(
        target.x,
        target.width,
        viewport.x,
        viewport.width,
        details.horizontal_scroll,
    );
    let dy = axis_delta(
        target.y,
        target.height,
        viewport.y,
        viewport.height,
        details.vertical_scroll,
    );
    (dx != 0.0 || dy != 0.0).then_some(ScrollRequest { action, dx, dy })
}

#[cfg(test)]
#[path = "tests/focus_reveal_tests.rs"]
mod tests;
