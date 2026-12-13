//! The nodes whose modifier slices went stale after a collection: a measure
//! collects the slices of the nodes it measures, and a scene collects the
//! rest before it reads them.

use cranpose_core::{Applier, MemoryApplier, NodeId};

use super::{AppContext, schedule_draw_repass, with_render_state};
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

// Notes `node`, whose collected slices its chain just changed.
pub(crate) fn note_stale_modifier_slices(node: NodeId) {
    with_render_state(|state| state.stale_slices.borrow_mut().push(node));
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

    /// Collects the modifier slices of this app's nodes whose modifier chains
    /// changed after their slices were collected, so that a scene built next
    /// reads current slices. Call it before the scene reads the applier.
    pub fn collect_stale_modifier_slices(&self, applier: &mut MemoryApplier) {
        let mut nodes = std::mem::take(&mut *self.state.stale_slices.borrow_mut());
        for &id in &nodes {
            let Ok(node) = applier.get_mut(id) else {
                continue;
            };
            let node = node.as_any_mut();
            if let Some(layout) = node.downcast_mut::<LayoutNode>() {
                layout.update_modifier_slices();
            } else if let Some(subcompose) = node.downcast_mut::<SubcomposeLayoutNode>() {
                subcompose.update_modifier_slices();
            }
        }
        nodes.clear();
        let mut held = self.state.stale_slices.borrow_mut();
        if held.is_empty() {
            *held = nodes;
        }
    }
}
