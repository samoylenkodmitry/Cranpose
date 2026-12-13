//! The nodes whose modifier slices went stale after a collection, which a
//! scene collects before it reads them. An app that builds no scene notes
//! none.

use cranpose_core::{Applier, MemoryApplier, Node, NodeId};

use super::{AppContext, current_app_context, schedule_draw_repass, with_render_state};
use crate::{subcompose_layout::SubcomposeLayoutNode, widgets::nodes::LayoutNode};

pub(crate) fn schedule_modifier_slices_repass(node_id: NodeId) {
    with_render_state(|state| {
        state
            .modifier_slice_repasses
            .borrow_mut()
            .schedule_repass(node_id);
    });
    schedule_draw_repass(node_id);
}

// Notes `node`, whose slices went stale, once a scene collects slices.
pub(crate) fn note_stale_modifier_slices(node: NodeId) {
    with_render_state(|state| {
        if let Some(nodes) = &mut *state.stale_slices.borrow_mut() {
            nodes.push(node);
        }
    });
}

fn update_modifier_slices(node: &mut dyn Node) {
    let node = node.as_any_mut();
    if let Some(layout) = node.downcast_mut::<LayoutNode>() {
        layout.update_modifier_slices();
    } else if let Some(subcompose) = node.downcast_mut::<SubcomposeLayoutNode>() {
        subcompose.update_modifier_slices();
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl AppContext {
    // Notes `node`, which a pass placed where the scene did not draw it: the
    // scene reads it next and collects its slices first when they are stale.
    pub(crate) fn note_placed_slices(&self, node: NodeId) {
        if let Some(nodes) = &mut *self.state.stale_slices.borrow_mut() {
            nodes.push(node);
        }
    }

    // Marks stale the slices of the nodes a repass asked to collect again.
    pub(crate) fn mark_slice_repasses_stale(&self, applier: &mut MemoryApplier) {
        for id in self.take_modifier_slice_repass_nodes() {
            let Ok(node) = applier.get_mut(id) else {
                continue;
            };
            let node = node.as_any_mut();
            if let Some(layout) = node.downcast_mut::<LayoutNode>() {
                layout.mark_modifier_slices_dirty();
            } else if let Some(subcompose) = node.downcast_mut::<SubcomposeLayoutNode>() {
                subcompose.mark_modifier_slices_dirty();
            }
        }
    }
}

/// Collects the modifier slices of the current app's nodes whose slices went
/// stale after they were collected, so that a scene that reads `applier` next
/// reads current slices. An app's first collection takes every node.
pub fn collect_stale_modifier_slices(applier: &mut MemoryApplier) {
    let Some(context) = current_app_context() else {
        return;
    };
    let noted = context
        .state
        .stale_slices
        .borrow_mut()
        .as_mut()
        .map(std::mem::take);
    let Some(mut nodes) = noted else {
        // No node noted its slices before the first scene.
        applier.for_each_node_mut(update_modifier_slices);
        *context.state.stale_slices.borrow_mut() = Some(Vec::new());
        return;
    };
    for &id in &nodes {
        if let Ok(node) = applier.get_mut(id) {
            update_modifier_slices(node);
        }
    }
    nodes.clear();
    if let Some(held) = &mut *context.state.stale_slices.borrow_mut()
        && held.is_empty()
    {
        *held = nodes;
    }
}
