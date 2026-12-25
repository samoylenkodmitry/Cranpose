// Intrinsic size queries on layout nodes, through their modifier chains and
// measure policies without measuring or placing them.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::{Measurables, MeasurePolicy};

use super::{
    LayoutBuilderState, LayoutNodeMeasure,
    coordinator_chain::CoordinatorFrame,
    frame_layout_arena::VecPools,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{ChildPass, DeferredParentDataDrop, ReboundChildren},
};
use crate::widgets::nodes::{IntrinsicKind, LayoutNode};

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
        let visited = applier.with_node::<LayoutNode, _>(node_id, |node| {
            LayoutNodeMeasure::bind(node, (ChildPass::Intrinsics, self))
        });
        let LayoutNodeMeasure {
            parts,
            chain,
            children,
        } = match visited {
            Ok(bound) => bound,
            Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let _child_errors = self.child_error.enter();
        let mut dropped_parent_data = DeferredParentDataDrop::default();
        if let ReboundChildren::First(bound) = children {
            self.bind_changed_children(
                &applier,
                (node_id, &parts),
                bound,
                ChildPass::Intrinsics,
                &mut dropped_parent_data,
            );
        }
        drop(applier);
        dropped_parent_data.finish();

        let runtime_state = parts.runtime_state().borrow();
        let child_states = runtime_state.child_states();
        let child_list = ChildMeasurableList::new(child_states, self);
        let children = child_list.measurables(&chain);
        let value = if chain.uses_chain {
            let mut pools = VecPools::acquire(&self.frame_arena);
            let scope = crate::density::DensityMeasureScope::new(chain.density);
            let frame =
                CoordinatorFrame::new(self, runtime_state.measure_policy(), &scope, children);
            let (value, _) = self.with_open_chain(node_id, &mut pools.placements, || {
                runtime_state.coordinator_chain.intrinsic(&frame, kind)
            });
            value
        } else {
            policy_intrinsic(runtime_state.measure_policy(), children, kind)
        };
        match self.child_error.take() {
            Some(err) => Err(err),
            None => Ok(Some(value)),
        }
    }
}
