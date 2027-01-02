// The measure of a node through a modifier chain with a coordinator that is not
// direct.

use std::rc::Rc;

use cranpose_ui_layout::{AlignmentLines, Constraints, MeasurableList, Measurables, Placement};

use super::{MeasuredParent, ModifierChainMeasurement, Outcome};
use crate::{
    layout::{
        LayoutBuilderState, ModifierChainInputs, OwnSize,
        chain_measure_trace::ChainMeasureTrace,
        coordinator_chain::CoordinatorFrame,
        layout_child_measurable::ChildMeasurableList,
        layout_child_measure_state::{ChildPass, ChildPlacements, ReadIntrinsicsCarry},
    },
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, MeasuredHold},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the measure of a general chain in its file"
)]
impl LayoutBuilderState {
    // Out of line so `Direct` and `Bypass` nodes in `measure_changed_layout_parts`
    // keep their exact register layout while general chains stay out of the hot frame.
    #[inline(never)]
    pub(super) fn measure_through_non_direct_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        prev_geometry: (Size, Point),
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        (placements, out_hold): (&mut Vec<Placement>, &mut MeasuredHold),
    ) -> ModifierChainMeasurement {
        let mut measurement = measure_through_general_chain(
            (self, parent),
            children,
            scope,
            (chain, constraints, hold_demand),
            prev_geometry,
            &mut *placements,
            out_hold,
        );
        // The window root node is a layout modifier that no direct chain
        // holds, so a window root measures here.
        if chain.window_root {
            let child_list =
                ChildMeasurableList::new(parent.child_states, self, ChildPass::Measure);
            place_popup_layer(&child_list, &measurement, placements);
            measurement.seen_size = Size::default();
            measurement.own_size = OwnSize::InLayoutState;
            measurement.alignment_lines = AlignmentLines::default();
        } else if let Some(centered) = self.center_node(
            parent.node_id,
            measurement.size,
            constraints,
            chain.density.density(),
        ) {
            measurement.center(centered, out_hold);
        }
        if measurement.outcome != Outcome::ChildrenStay {
            let placements = ChildPlacements::new(placements);
            measurement.outcome =
                self.settle_children(parent, placements, ReadIntrinsicsCarry::Fresh);
        }
        measurement
    }
}

// Measures a window root's popup layer at the window root's own size and
// places it over the whole node: the measure policy laid out the other
// children only.
#[cold]
#[inline(never)]
fn place_popup_layer(
    child_list: &ChildMeasurableList<'_>,
    measurement: &ModifierChainMeasurement,
    placements: &mut Vec<Placement>,
) {
    let Some(layer) = child_list.popup_layer() else {
        return;
    };
    // Through the list as a trait object, as a measure policy measures a
    // child: a direct call gives the child measure a caller that changes its
    // inlining on every node's path (+0.07% instructions on a shrinking
    // layout).
    let list: &dyn MeasurableList = child_list;
    let placeable = list.measure(
        layer,
        Constraints::tight(measurement.size.width, measurement.size.height),
    );
    placements.push(Placement::new(
        placeable.node_id(),
        -measurement.content_offset.x,
        -measurement.content_offset.y,
        0.0,
    ));
}

fn measure_through_general_chain(
    (pass, parent): (&LayoutBuilderState, MeasuredParent<'_>),
    children: Measurables<'_>,
    scope: &crate::density::DensityMeasureScope,
    (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
    prev_geometry: (Size, Point),
    placements: &mut Vec<Placement>,
    out_hold: &mut MeasuredHold,
) -> ModifierChainMeasurement {
    let coordinators = &parent.runtime_state.coordinator_chain;
    let policy = parent.runtime_state.measure_policy();
    let trace = ChainMeasureTrace::keeping(parent.kept);
    let local_leaf = !chain.window_root
        && children.is_empty()
        && parent.runtime_state.has_empty_measure_policy()
        && coordinators.single_leaf().is_some();
    let mut frame = if local_leaf {
        CoordinatorFrame::new_local(policy, scope, children)
    } else {
        CoordinatorFrame::new(pass, policy, scope, children)
    };
    frame.trace_to(&trace);
    let (measured, alignment_lines) = if local_leaf {
        let measured = coordinators.measure(&frame, constraints);
        (measured, frame.take_local_lines())
    } else {
        pass.with_open_chain(parent.node_id, placements, || {
            coordinators.measure(&frame, constraints)
        })
    };
    let invalidations = frame.take_invalidations();
    let size = measured.size;
    let density = cranpose_ui_layout::MeasureScope::density(scope);
    let children_stay = trace.needed_no_policy();
    if !children_stay
        && !children.is_empty()
        && let Some(answer) = trace.policy.get()
    {
        pass.note_policy_answer(parent.node_id, parent.parts.cache(), answer);
    }
    *out_hold = if children_stay || chain.window_root || hold_demand == HoldDemand::Skip {
        MeasuredHold::default()
    } else {
        // A changed text answers the first question with no hold, to
        // save the work. The second answer is its hold.
        let mut first = true;
        loop {
            let held = coordinators.measured_hold(
                density,
                policy,
                children,
                (constraints, &trace),
                size,
                prev_geometry,
            );
            if held.is_some() || !std::mem::take(&mut first) || hold_demand != HoldDemand::Retry {
                break held;
            }
        }
    };
    ModifierChainMeasurement {
        size,
        seen_size: size,
        inner_size: trace.inner_size(),
        alignment_lines,
        content_offset: Point {
            x: measured.content_offset.x - chain.offset.x,
            y: measured.content_offset.y - chain.offset.y,
        },
        offset: chain.offset,
        own_size: OwnSize::AsSeen,
        ignores_child_sizes: !children_stay
            && !chain.window_root
            && !children.is_empty()
            && coordinators.ignores_child_sizes(parent.runtime_state, policy, children, &trace),
        invalidations,
        outcome: if children_stay {
            Outcome::ChildrenStay
        } else {
            Outcome::Stands
        },
    }
}
