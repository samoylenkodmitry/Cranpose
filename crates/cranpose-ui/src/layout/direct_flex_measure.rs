// Fast-path measurement for containers backed by `FlexMeasurePolicy` with no
// non-direct modifiers, keeping `VecPools`, `DensityMeasureScope`, and general
// fallback stack frames out of the hot container path.

use std::rc::Rc;

use cranpose_core::{NodeError, NodeId};
use cranpose_ui_layout::{AlignmentLines, Constraints};

use super::{
    super::{
        LayoutBuilderState, LayoutRuntimeState, ModifierChainInputs, OwnSize,
        direct_chain::{AskHold, DirectIntrinsicLeaf, DirectMeasure, HeldLinks},
        layout_child_measure_state::ReadIntrinsicsCarry,
        policies::{DirectFlexParent, FlexMeasurePolicy},
    },
    DirectFlexMeasureFn, ModifierChainMeasurement, PassCleanup,
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, LayoutParts, MeasuredHold},
};

#[inline(never)]
pub(super) fn run_direct_flex_measure(
    pass: &Rc<LayoutBuilderState>,
    (node_id, parts): (NodeId, &Rc<LayoutParts>),
    runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
    measure_flex: DirectFlexMeasureFn,
    chain: ModifierChainInputs,
    prev_geometry: (Size, Point),
    constraints: Constraints,
) -> Result<Option<Size>, Box<NodeError>> {
    let _child_errors = pass.child_error.enter();
    let mut hold = MeasuredHold::None;
    let measurement = {
        let Some(flex) = runtime_state.flex_measure_policy() else {
            unreachable!("caller checked direct_flex_measure_fn");
        };
        let child_states = runtime_state.child_states();
        let cleanup = PassCleanup(child_states);
        pass.context.measure_reads.note_non_reading(node_id);
        let hold_demand = parts.cache().hold_demand(constraints);
        let direct = DirectFlexParent {
            parent_id: node_id,
            parent_parts: parts,
            children: child_states,
            pass,
            start_revision: parts.cache().revision(),
            read_mask: ReadIntrinsicsCarry::Fresh.flag_mask(),
        };
        let measured = if !chain.uses_chain {
            measure_direct_flex_bare(
                &direct,
                (measure_flex, flex),
                (chain, constraints, hold_demand),
                &mut hold,
            )
        } else {
            measure_direct_flex_direct_chain(
                pass,
                (&runtime_state, &direct),
                (measure_flex, flex),
                (chain, constraints, hold_demand),
                &mut hold,
            )
        };
        cleanup.disarm();
        measured
    };
    pass.finish_layout_parts_measure(
        (node_id, parts),
        runtime_state,
        prev_geometry,
        constraints,
        &measurement,
        &hold,
    )
}

#[inline]
fn measure_direct_flex_bare(
    direct: &DirectFlexParent<'_>,
    (measure_flex, flex): (DirectFlexMeasureFn, &FlexMeasurePolicy),
    (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
    hold: &mut MeasuredHold,
) -> ModifierChainMeasurement {
    let ask_hold = if hold_demand == HoldDemand::Skip {
        AskHold::Skip
    } else {
        AskHold::Compute
    };
    let measured = measure_flex(flex, direct, constraints, ask_hold, hold);
    ModifierChainMeasurement {
        size: measured.size,
        seen_size: measured.size,
        inner_size: None,
        alignment_lines: AlignmentLines::default(),
        content_offset: Point::default(),
        offset: chain.offset,
        own_size: OwnSize::AsSeen,
        ignores_child_sizes: false,
        invalidations: 0,
        outcome: measured.outcome,
    }
}

#[inline]
fn measure_direct_flex_direct_chain(
    pass: &Rc<LayoutBuilderState>,
    (runtime_state, direct): (&LayoutRuntimeState, &DirectFlexParent<'_>),
    (measure_flex, flex): (DirectFlexMeasureFn, &FlexMeasurePolicy),
    (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
    hold: &mut MeasuredHold,
) -> ModifierChainMeasurement {
    debug_assert!(
        runtime_state.answered_sizes()
            == super::super::apparent_size::AnsweredSizes::KeepConstraints,
        "FlexMeasurePolicy keeps constraints"
    );
    let coordinators = &runtime_state.coordinator_chain;
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    if let Some(pair) = coordinators.two_direct()
        && let Some(fsp) =
            super::super::direct_chain::FixedSizePaddingEntry::try_enter(pair, constraints)
    {
        let measured = measure_flex(flex, direct, fsp.inner, AskHold::Skip, hold);
        let ask_hold = if hold_demand == HoldDemand::Skip {
            AskHold::Skip
        } else {
            AskHold::Compute
        };
        let (outer_size, moved) = fsp.leave(pair, measured.size, ask_hold, hold);
        if moved {
            coordinators.mark_moved();
        }
        return ModifierChainMeasurement {
            size: outer_size,
            seen_size: outer_size,
            inner_size: Some(measured.size),
            alignment_lines: AlignmentLines::default(),
            content_offset: Point {
                x: fsp.padding - chain.offset.x,
                y: fsp.padding - chain.offset.y,
            },
            offset: chain.offset,
            own_size: OwnSize::AsSeen,
            ignores_child_sizes: false,
            invalidations: 0,
            outcome: measured.outcome,
        };
    }
    let density = chain.density.density();
    let initial_held = if hold_demand == HoldDemand::Skip {
        HeldLinks::None
    } else {
        HeldLinks::AllAndPolicy
    };
    let leaf = DirectIntrinsicLeaf::Policy {
        node_id: direct.parent_id,
        policy: runtime_state.measure_policy(),
        child_states: &direct.children,
        chain_inputs: &chain,
        cache: direct.parent_parts.cache(),
        pass,
    };
    let entry = coordinators.enter_direct(constraints, density, initial_held, &leaf);
    let direct_with_carry = DirectFlexParent {
        read_mask: entry.read_intrinsics_carry().flag_mask(),
        ..*direct
    };
    let measured = measure_flex(
        flex,
        &direct_with_carry,
        entry.inner,
        entry.asks_policy_hold(),
        hold,
    );
    let mut measure = DirectMeasure::of_policy(measured.size, AlignmentLines::default(), hold);
    coordinators.exit_direct(&entry, &mut measure);
    if entry.is_alone() {
        measure.hold.mark_alone();
    }
    ModifierChainMeasurement::from_direct_measure(
        &measure,
        measured.size,
        chain.offset,
        measured.outcome,
    )
}
