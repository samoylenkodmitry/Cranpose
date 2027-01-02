// The measure of a node through a modifier chain with a coordinator that is not
// direct.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::{AlignmentLines, Constraints, MeasurableList, Measurables, Placement};

use super::{MeasuredParent, ModifierChainMeasurement, Outcome, PassCleanup};
use crate::{
    layout::{
        LayoutBuilderState, LayoutRuntimeState, ModifierChainInputs, OwnSize,
        chain_measure_trace::ChainMeasureTrace,
        coordinator_chain::{CoordinatorFrame, PolicyLeaf},
        frame_layout_arena::VecPools,
        kept_policy::KeptPolicy,
        layout_child_measurable::ChildMeasurableList,
        layout_child_measure_state::{ChildPass, ChildPlacements, ReadIntrinsicsCarry},
    },
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, LayoutParts, MeasuredHold, PolicyAnswer},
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
        kept: Option<&KeptPolicy<'_>>,
        (children, scope): (Measurables<'_>, &crate::density::DensityMeasureScope),
        prev_geometry: (Size, Point),
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        (placements, out_hold): (&mut Vec<Placement>, &mut MeasuredHold),
    ) -> ModifierChainMeasurement {
        let mut measurement = measure_through_general_chain(
            (self, parent),
            kept,
            (children, scope),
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
        if !kept.is_some_and(KeptPolicy::stands) {
            let placements = ChildPlacements::new(placements);
            measurement.outcome =
                self.settle_children(parent, placements, ReadIntrinsicsCarry::Fresh);
        }
        measurement
    }

    // Runs the modifiers of a node again at the constraints that it measured
    // with, while the `answer` of its measure policy holds. They may ask the
    // policy for other constraints than before: then the node measures.
    #[cold]
    #[inline(never)]
    pub(in crate::layout) fn run_modifiers_alone(
        self: &Rc<Self>,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
        constraints: Constraints,
        answer: PolicyAnswer,
    ) -> Result<Option<Size>, Box<NodeError>> {
        let _child_errors = self.child_error.enter();
        let chain = runtime_state.coordinator_chain.cached_inputs();
        let layout_state = parts.layout_state();
        let prev_geometry = (layout_state.size(), layout_state.content_offset());
        let mut hold = MeasuredHold::None;
        let (measurement, children_stay) = {
            let child_states = runtime_state.child_states();
            let cleanup = PassCleanup(child_states);
            let mut pools = VecPools::acquire(&self.frame_arena);
            // What the measure policy read stays with the node.
            let _reading = self.context.measure_reads.reading_more(node_id);
            let child_list = ChildMeasurableList::new(child_states, self, ChildPass::Measure);
            let parent = MeasuredParent {
                node_id,
                parts,
                runtime_state: &runtime_state,
                child_states,
                start_revision: Some(parts.cache().revision()),
            };
            let children = child_list.measurables(&chain);
            let scope = crate::density::DensityMeasureScope::new(chain.density);
            let policy = PolicyLeaf {
                measure_policy: runtime_state.measure_policy(),
                scope: &scope,
                measurables: children,
            };
            let kept = KeptPolicy::new(policy, answer);
            let measurement = self.measure_through_non_direct_chain(
                parent,
                Some(&kept),
                (children, &scope),
                prev_geometry,
                (chain, constraints, parts.cache().hold_demand(constraints)),
                (&mut pools.placements, &mut hold),
            );
            cleanup.disarm();
            (measurement, kept.stands())
        };
        // The node keeps the other constraints for which its measurement holds
        // when the children stay.
        if !children_stay {
            return self.finish_layout_parts_measure(
                (node_id, parts),
                runtime_state,
                prev_geometry,
                constraints,
                &measurement,
                &hold,
            );
        }
        let geometry = runtime_state.coordinator_chain.finish_measured_geometry(
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        drop(runtime_state);
        self.commit_geometry((node_id, parts), prev_geometry, geometry, &measurement);
        let mut measured = measurement.measured_node();
        self.complete_lines(node_id, parts, &mut measured);
        parts
            .cache()
            .store_measurement(constraints, measured, prev_geometry.0);
        parts.cache().clear_measure_and_layout_dirt();
        self.mark_invalidations(node_id, measurement.invalidations);
        Ok(Some(measured.size))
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
    kept: Option<&KeptPolicy<'_>>,
    (children, scope): (Measurables<'_>, &crate::density::DensityMeasureScope),
    (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
    prev_geometry: (Size, Point),
    placements: &mut Vec<Placement>,
    out_hold: &mut MeasuredHold,
) -> ModifierChainMeasurement {
    let coordinators = &parent.runtime_state.coordinator_chain;
    let policy = parent.runtime_state.measure_policy();
    let trace = ChainMeasureTrace::default();
    let local_leaf = !chain.window_root
        && children.is_empty()
        && parent.runtime_state.has_empty_measure_policy()
        && coordinators.single_leaf().is_some();
    let mut frame = if let Some(kept) = kept {
        CoordinatorFrame::for_leaf(pass, cranpose_ui_layout::MeasureScope::density(scope), kept)
    } else if local_leaf {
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
    let children_stay = kept.is_some_and(KeptPolicy::stands);
    if !children.is_empty()
        && let Some(mover) = pass.context.content_moves().mover.get()
        && let Some(answer) = trace.policy.get()
    {
        (mover.note_answer)(pass, parent.node_id, parent.parts.cache(), answer);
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
        outcome: Outcome::Stands,
    }
}
