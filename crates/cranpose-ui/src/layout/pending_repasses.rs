// The nodes that asked for a layout or a measure since the last pass.

use cranpose_core::{Applier, MemoryApplier, NodeError, NodeId};

use crate::render_state::AppContext;

pub(super) fn process_pending_layout_repasses(
    context: &AppContext,
    applier: &mut MemoryApplier,
    root: NodeId,
) -> Result<(), NodeError> {
    context.mark_slice_repasses_stale(applier);
    let measure_repass_nodes = context.take_measure_repass_nodes();
    let repass_nodes = context.take_measured_layout_repasses();
    let moves = context.content_moves();
    let asked = !moves.asked.borrow().is_empty();
    if measure_repass_nodes.is_empty() && repass_nodes.is_empty() && !asked {
        return Ok(());
    }
    for node_id in measure_repass_nodes {
        cranpose_core::bubble_measure_dirty(applier as &mut dyn Applier, node_id);
    }
    for node_id in repass_nodes {
        cranpose_core::bubble_layout_dirty(applier as &mut dyn Applier, node_id);
    }
    if asked && let Some(mover) = moves.mover.get() {
        (mover.mark)(applier, moves);
    }
    applier.get_mut(root)?.mark_descendant_needs_layout(false);
    Ok(())
}
