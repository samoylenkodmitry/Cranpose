//! The nodes whose modifier slices went stale after a collection, which a
//! scene collects before it reads them. An app that builds no scene notes
//! none.

use cranpose_core::{Applier, MemoryApplier, Node, NodeId};

use super::{AppContext, RenderState, current_app_context, schedule_draw_repass, with_render_state};

// Who collects the modifier slices of a layout node that takes an id.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SliceCollector {
    // A scene of the node's app collected slices: the node collects its own.
    Node,
    // No scene of the app collected slices: the first one collects every node.
    FirstScene,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl RenderState {
    pub(super) fn slice_collector(&self) -> SliceCollector {
        if self.stale_slices.borrow().is_some() {
            SliceCollector::Node
        } else {
            SliceCollector::FirstScene
        }
    }
}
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
