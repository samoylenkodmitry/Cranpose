//! The repasses that collect a node's modifier slices again.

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
