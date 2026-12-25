// Intrinsic size queries on layout nodes, through their modifier chains and
// measure policies without measuring or placing them.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::{Measurables, MeasurePolicy};

use super::{
    LayoutBuilderState,
    coordinator_chain::CoordinatorFrame,
    direct_chain::DirectIntrinsicLeaf,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{ChildPass, DeferredParentDataDrop},
};
use crate::widgets::nodes::{IntrinsicKind, LayoutNode, LayoutParts};

// The intrinsic size `kind` names, of a measure policy over `measurables`.
pub(super) fn policy_intrinsic(
    policy: &dyn MeasurePolicy,
    measurables: Measurables<'_>,
    kind: IntrinsicKind,
) -> f32 {
    match kind {
        IntrinsicKind::MinWidth(height) => policy.min_intrinsic_width(measurables, height),
        IntrinsicKind::MaxWidth(height) => policy.max_intrinsic_width(measurables, height),
        IntrinsicKind::MinHeight(width) => policy.min_intrinsic_height(measurables, width),
        IntrinsicKind::MaxHeight(width) => policy.max_intrinsic_height(measurables, width),
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "intrinsic queries live in their own module"
)]
impl LayoutBuilderState {
    // The intrinsic size `kind` names of a synced layout node directly from
    // its `LayoutParts`, without borrowing `MemoryApplier`, acquiring placement
    // pools, or opening an alignment-line chain.
    pub(super) fn layout_parts_intrinsic(
        self: &Rc<Self>,
        parts: &LayoutParts,
        kind: IntrinsicKind,
    ) -> Result<f32, NodeError> {
        let runtime_state = parts.runtime_state().borrow();
        let chain = runtime_state.coordinator_chain.cached_inputs(self);
        let child_states = runtime_state.child_states();
        let has_children = !child_states.is_empty();
        let _child_errors = has_children.then(|| self.child_error.enter());
        let child_list = ChildMeasurableList::new(child_states, self, ChildPass::Intrinsics);
        let children = child_list.measurables(&chain);
        let policy = runtime_state.measure_policy();
        let value = if !chain.uses_chain {
            policy_intrinsic(policy, children, kind)
        } else if runtime_state.coordinator_chain.is_direct() {
            runtime_state.coordinator_chain.direct_intrinsic(
                chain.density.density(),
                DirectIntrinsicLeaf::Policy {
                    policy,
                    measurables: children,
                },
                kind,
            )
        } else {
            let scope = crate::density::DensityMeasureScope::new(chain.density);
            let frame = CoordinatorFrame::for_intrinsic(self, policy, &scope, children);
            runtime_state.coordinator_chain.intrinsic(&frame, kind)
        };
        drop(runtime_state);
        if has_children && let Some(err) = self.child_error.take() {
            return Err(err);
        }
        Ok(value)
    }

    // The intrinsic size `kind` names of a layout node, through its modifier
    // chain and measure policy, as Compose computes it: no measure, no
    // placement, and the node's measurement cache stays as it was. `None`
    // when the node is not a layout node.
    pub(super) fn layout_node_intrinsic(
        self: &Rc<Self>,
        node_id: NodeId,
        kind: IntrinsicKind,
    ) -> Result<Option<f32>, NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return Ok(None);
        };
        let parts = match applier.with_node::<LayoutNode, _>(node_id, |node| {
            self.sync_node_modifiers(node);
            Rc::clone(node.layout_parts())
        }) {
            Ok(parts) => parts,
            Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        if parts.cache().children_dirty() {
            let mut dropped_parent_data = DeferredParentDataDrop::default();
            self.sync_layout_children(&applier, (node_id, &parts), &mut dropped_parent_data);
            drop(applier);
            dropped_parent_data.finish();
        } else {
            drop(applier);
        }
        self.layout_parts_intrinsic(&parts, kind).map(Some)
    }
}
