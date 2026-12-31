// Fast-path measurement for childless leaves (single leaf modifiers such as
// `TextModifierNode` and zero-size direct leaves such as fixed-size `Box`es),
// bypassing the general modifier-chain and measure-policy stack frame.

use std::sync::OnceLock;

use cranpose_core::NodeId;
use cranpose_foundation::ModifierNode;
use cranpose_ui_layout::{AlignmentLines, Constraints};

use super::super::{LayoutBuilderState, LayoutRuntimeState, MeasuredNode, OwnSize};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, LayoutParts, MeasuredHold},
};

// How much work a registered single-node leaf measure performs to build a
// `ConstraintsHold`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeafHoldRequest {
    Skip,
    IfUnchanged,
    Compute,
}

// Output of a self-contained single-node leaf measure that replaces policy +
// coordinator traversal when registered; its hold is written into the caller's
// `MeasuredHold` slot so the return value stays compact.
pub(crate) struct LeafMeasure {
    pub(crate) size: Size,
    pub(crate) alignment_lines: AlignmentLines,
}

type OneLeafMeasureFn =
    fn(&dyn ModifierNode, Constraints, LeafHoldRequest, &mut MeasuredHold) -> Option<LeafMeasure>;

// Populated once a leaf provider (such as `TextModifierNode`) is instantiated,
// keeping a static link edge out of binaries that construct none.
static ONE_LEAF_MEASURE: OnceLock<OneLeafMeasureFn> = OnceLock::new();

pub(crate) fn register_one_leaf_measure(measure: OneLeafMeasureFn) {
    if ONE_LEAF_MEASURE.get().is_none() {
        ONE_LEAF_MEASURE.get_or_init(|| measure);
    }
}

#[cold]
#[inline(never)]
fn measure_single_leaf_node(
    pass: &LayoutBuilderState,
    node_id: NodeId,
    leaf_node: &std::cell::RefCell<dyn ModifierNode>,
    constraints: Constraints,
    hold_request: LeafHoldRequest,
    out_hold: &mut MeasuredHold,
) -> Option<LeafMeasure> {
    let measure_leaf = ONE_LEAF_MEASURE.get().copied()?;
    let borrowed = leaf_node.try_borrow().ok()?;
    let _reading = pass.context.measure_reads.reading(node_id);
    measure_leaf(&*borrowed, constraints, hold_request, out_hold)
}

#[inline]
pub(super) fn try_measure_leaf<'a>(
    pass: &LayoutBuilderState,
    (node_id, parts): (NodeId, &LayoutParts),
    runtime_state: std::cell::Ref<'a, LayoutRuntimeState>,
    prev_geometry: (Size, Point),
    constraints: Constraints,
) -> Result<Size, std::cell::Ref<'a, LayoutRuntimeState>> {
    let mut hold = MeasuredHold::None;
    let (size, alignment_lines, moved_coordinators, ordinal_one_fills) =
        if let Some(single_leaf) = runtime_state.coordinator_chain.single_leaf() {
            let hold_request = match parts.cache().hold_demand(constraints) {
                HoldDemand::Skip => LeafHoldRequest::Skip,
                HoldDemand::Once => LeafHoldRequest::IfUnchanged,
                HoldDemand::Retry => LeafHoldRequest::Compute,
            };
            let leaf = match single_leaf {
                super::super::coordinator_node::SingleLeaf::TextSlab(handle) => {
                    let Ok(borrowed) = handle.try_borrow_node() else {
                        return Err(runtime_state);
                    };
                    let _reading = pass.context.measure_reads.reading(node_id);
                    Some(borrowed.measure_text_node_in(
                        Some(&pass.context),
                        constraints,
                        hold_request,
                        &mut hold,
                    ))
                }
                super::super::coordinator_node::SingleLeaf::Node(leaf_node) => {
                    measure_single_leaf_node(
                        pass,
                        node_id,
                        leaf_node,
                        constraints,
                        hold_request,
                        &mut hold,
                    )
                }
            };
            let Some(leaf) = leaf else {
                return Err(runtime_state);
            };
            let moved = runtime_state
                .coordinator_chain
                .note_single_leaf_geometry(prev_geometry, leaf.size);
            let ordinal_one_fills = runtime_state
                .coordinator_chain
                .ordinal_one_fills_node(leaf.size, Point::default());
            drop(runtime_state);
            (leaf.size, leaf.alignment_lines, moved, ordinal_one_fills)
        } else if runtime_state.measure_policy.is_zero_when_childless() {
            let hold_demand = parts.cache().hold_demand(constraints);
            let Some((size, inner_size)) = runtime_state
                .coordinator_chain
                .try_measure_zero_size_leaf(constraints, hold_demand, &mut hold)
            else {
                return Err(runtime_state);
            };
            runtime_state.coordinator_chain.note_measured_geometry(
                prev_geometry,
                (size, Point::default()),
                inner_size,
            );
            let moved = runtime_state.take_moved_coordinators();
            let ordinal_one_fills = runtime_state
                .coordinator_chain
                .ordinal_one_fills_node(size, Point::default());
            drop(runtime_state);
            (size, AlignmentLines::default(), moved, ordinal_one_fills)
        } else {
            return Err(runtime_state);
        };
    let layout_state = parts.layout_state();
    layout_state.set_places_children_with_z_index(false);
    if moved_coordinators && prev_geometry.0 == size {
        layout_state.note_geometry_change(node_id, &pass.context);
    }
    layout_state.set_size(Some(node_id), size, &pass.context);
    if (prev_geometry.1.x.to_bits() | prev_geometry.1.y.to_bits()) != 0 {
        layout_state.set_content_offset(Some(node_id), Point::default());
    }
    if ordinal_one_fills {
        layout_state.mark_ordinal_one_fills_node();
    } else {
        layout_state.clear_ordinal_one_fills_node();
    }
    let mut measured = MeasuredNode {
        size,
        offset: Point::default(),
        alignment_lines,
        own_size: OwnSize::AsSeen,
    };
    pass.complete_lines(node_id, parts, &mut measured);
    parts
        .cache()
        .store_held_measurement(constraints, &measured, &hold, false);
    Ok(size)
}
