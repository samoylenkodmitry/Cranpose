// The nodes that asked for a layout or a measure since the last pass.

use cranpose_core::{Applier, MemoryApplier, NodeError, NodeId};

use super::content_moves::mark_moved;
use crate::render_state::AppContext;

pub(super) fn process_pending_layout_repasses(
    context: &AppContext,
    applier: &mut MemoryApplier,
    root: NodeId,
) -> Result<(), NodeError> {
    context.mark_slice_repasses_stale(applier);
    let measure_repass_nodes = context.take_measure_repass_nodes();
    if measure_repass_nodes.is_empty() && !context.has_pending_layout_repasses() {
        return Ok(());
    }
    let mut moved = context.take_moved_nodes();
    moved.clear();
    let repass_nodes = context.take_layout_repasses(&mut moved);
    for node_id in measure_repass_nodes {
        cranpose_core::bubble_measure_dirty(applier as &mut dyn Applier, node_id);
    }
    for node_id in repass_nodes {
        cranpose_core::bubble_layout_dirty(applier as &mut dyn Applier, node_id);
    }
    moved.retain(|&node_id| mark_moved(applier, node_id));
    // The pass asks for each node that it visits.
    moved.sort_unstable();
    context.put_moved_nodes(moved);
    applier.get_mut(root)?.mark_descendant_needs_layout(false);
    Ok(())
}
