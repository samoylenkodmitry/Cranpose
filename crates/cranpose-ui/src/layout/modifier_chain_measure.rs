//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::{rc::Rc, sync::OnceLock};

use cranpose_core::{Applier, NodeError, NodeId};
use cranpose_foundation::ModifierNode;
use cranpose_ui_layout::{
    AlignmentLines, Constraints, ConstraintsHold, MeasurableList, Measurables, Placement,
};

use super::{
    CacheQuery, LayoutBuilderState, LayoutNodeContext, LayoutNodeVisit, LayoutRuntimeState,
    MeasuredNode, ModifierChainInputs, OwnSize,
    apparent_size::{AnsweredSizes, Centered},
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    direct_chain::{AskHold, DirectIntrinsicLeaf, DirectMeasure, HeldLinks},
    frame_layout_arena::VecPools,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{
        ChildPass, ChildPlacements, ChildStates, DeferredParentDataDrop, ReadIntrinsicsCarry,
    },
    live_layout_node::live_layout_node,
    policies::{DirectFlexMeasurement, DirectFlexParent, FlexMeasurePolicy},
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, LayoutNode, LayoutParts, MeasuredHold},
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
// coordinator traversal when registered.
pub(crate) struct LeafMeasure {
    pub(crate) size: Size,
    pub(crate) alignment_lines: AlignmentLines,
    pub(crate) hold: Option<ConstraintsHold>,
}

type OneLeafMeasureFn = fn(&dyn ModifierNode, Constraints, LeafHoldRequest) -> Option<LeafMeasure>;

// Populated once a leaf provider (such as `TextModifierNode`) is instantiated,
// keeping a static link edge out of binaries that construct none.
static ONE_LEAF_MEASURE: OnceLock<OneLeafMeasureFn> = OnceLock::new();

pub(crate) fn register_one_leaf_measure(measure: OneLeafMeasureFn) {
    if ONE_LEAF_MEASURE.get().is_none() {
        ONE_LEAF_MEASURE.get_or_init(|| measure);
    }
}

pub(crate) type DirectFlexMeasureFn =
    fn(&FlexMeasurePolicy, &DirectFlexParent<'_>, Constraints, AskHold) -> DirectFlexMeasurement;

// Populated once a `FlexMeasurePolicy` is constructed on the UI thread,
// keeping a static link edge to direct flex layout out of binaries (such as
// one-text web pages) that construct none.
pub(in crate::layout) fn register_direct_flex_measure(measure: DirectFlexMeasureFn) {
    crate::thread_state::cells(|cells| {
        if cells.direct_flex_measure.get().is_none() {
            cells.direct_flex_measure.set(Some(measure));
        }
    });
}

// A node as its measure reaches it.
#[derive(Clone, Copy)]
struct MeasuredParent<'a> {
    node_id: NodeId,
    parts: &'a Rc<LayoutParts>,
    runtime_state: &'a LayoutRuntimeState,
    child_states: ChildStates<'a>,
    // The revision of the node's cache as the measure started. `None` for a
    // node with no children.
    start_revision: Option<u32>,
    direct_flex: Option<DirectFlexMeasureFn>,
}

// Whether a measure stands, with its children settled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::layout) enum Outcome {
    Stands,
    // A child failed, or its measure invalidated the node.
    Discarded,
}

struct ModifierChainMeasurement {
    // Of the node itself.
    size: Size,
    seen_size: Size,
    inner_size: Option<Size>,
    alignment_lines: AlignmentLines,
    content_offset: Point,
    offset: Point,
    own_size: OwnSize,
    hold: MeasuredHold,
    ignores_child_sizes: bool,
    invalidations: u8,
    outcome: Outcome,
}

impl ModifierChainMeasurement {
    #[inline]
    fn measured_node(&self) -> MeasuredNode {
        MeasuredNode {
            size: self.seen_size,
            offset: self.offset,
            alignment_lines: self.alignment_lines,
            own_size: self.own_size,
        }
    }

    // Puts the node on the size that its parent sees. Under other constraints
    // it stands elsewhere, so it holds for none.
    #[cold]
    fn center(&mut self, centered: Centered) {
        let node = self.measured_node().centered(centered);
        self.seen_size = node.size;
        self.offset = node.offset;
        self.alignment_lines = node.alignment_lines;
        self.own_size = node.own_size;
        self.hold = MeasuredHold::default();
    }
}

struct RetryInvalidatedGuard {
    prev: Option<NodeId>,
}

impl Drop for RetryInvalidatedGuard {
    fn drop(&mut self) {
        crate::thread_state::cells(|cells| {
            cells.retrying_invalidated_layout.set(self.prev);
        });
    }
}

#[inline]
fn direct_flex_measure(
    runtime_state: &LayoutRuntimeState,
    chain: &ModifierChainInputs,
) -> Option<DirectFlexMeasureFn> {
    if chain.window_root || (chain.uses_chain && !runtime_state.coordinator_chain.is_direct()) {
        return None;
    }
    runtime_state.flex_measure_policy()?;
    crate::thread_state::cells(|cells| cells.direct_flex_measure.get())
}

// Clears per-pass flags on children if a child measure panics and unwinds
// before `settle_children` or `discard_layout_measure` runs.
struct PassCleanup<'a>(ChildStates<'a>);

#[inline]
fn policy_ignores_child_sizes(
    runtime_state: &LayoutRuntimeState,
    policy: &dyn cranpose_ui_layout::MeasurePolicy,
    children: Measurables<'_>,
    constraints: Constraints,
) -> bool {
    !children.is_empty()
        && runtime_state.may_ignore_child_sizes(constraints)
        && policy.ignores_child_sizes(children, constraints)
}

impl PassCleanup<'_> {
    #[inline]
    fn disarm(mut self) {
        self.0 = ChildStates::EMPTY;
    }
}

impl Drop for PassCleanup<'_> {
    #[inline]
    fn drop(&mut self) {
        if !self.0.is_empty() {
            clear_child_pass_flags(self.0);
        }
    }
}

#[cold]
#[inline(never)]
fn clear_child_pass_flags(children: ChildStates<'_>) {
    children.for_each(|child| {
        child.record().clear_pass_flags();
    });
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the chain measure in its file"
)]
impl LayoutBuilderState {
    pub(super) fn measure_layout_node(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        mut query: CacheQuery,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let mut dropped_parent_data = DeferredParentDataDrop::default();
        let parts = loop {
            let Ok(applier) = self.applier.try_borrow() else {
                return Ok(None);
            };
            let Some(node) = applier.typed_ref::<LayoutNode>(node_id) else {
                return Ok(None);
            };
            match self.visit_layout_node(
                &applier,
                node_id,
                node,
                constraints,
                query,
                &mut dropped_parent_data,
            ) {
                LayoutNodeVisit::Measure(parts) => break parts,
                LayoutNodeVisit::Cached(measured) => return Ok(Some(measured)),
                LayoutNodeVisit::Keep(kept_node) => {
                    drop(applier);
                    if let Some(kept) = self.keep_measurement(constraints, kept_node)? {
                        return Ok(Some(kept));
                    }
                    query = CacheQuery::Reuse;
                }
            }
        };
        dropped_parent_data.finish();
        self.measure_changed_layout_parts(node_id, &parts, constraints)
            .map(Some)
    }

    // Measures a layout node that was found changed, again when the measure
    // itself invalidated it. Out of line: a kept or cached node, which most
    // visits find, returns without the stack room and registers of the measure.
    #[inline(never)]
    pub(super) fn measure_changed_layout_parts(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
    ) -> Result<MeasuredNode, NodeError> {
        match self.run_layout_parts_measure(node_id, parts, constraints)? {
            Some(measured) => Ok(measured),
            None => self.retry_invalidated_layout_node(node_id, constraints, Rc::clone(parts)),
        }
    }

    #[cold]
    #[inline(never)]
    fn retry_invalidated_layout_node(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        parts: Rc<LayoutParts>,
    ) -> Result<MeasuredNode, NodeError> {
        let Some(prev) = crate::thread_state::cells(|cells| {
            if cells.retrying_invalidated_layout.get() == Some(node_id) {
                return None;
            }
            Some(cells.retrying_invalidated_layout.replace(Some(node_id)))
        }) else {
            return Ok(parts.held_measurement().unwrap_or_else(|| {
                parts
                    .layout_state()
                    .set_size(Some(node_id), Size::default(), &self.context);
                MeasuredNode::default()
            }));
        };
        drop(parts);
        let _guard = RetryInvalidatedGuard { prev };
        self.measure_node(node_id, constraints, CacheQuery::Reuse)
    }

    // Measures the node through its modifier chain and measure policy with one
    // borrow of `parts.runtime_state()` and stores the measurement in `parts`.
    // `None` when the measure of a child invalidated the node.
    #[inline]
    fn run_layout_parts_measure(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let runtime_state = parts.runtime_state().borrow();
        let has_children = runtime_state.has_children();
        let layout_state = parts.layout_state();
        let prev_geometry = (layout_state.size(), layout_state.content_offset());
        let runtime_state = if !has_children
            && !runtime_state.coordinator_chain.is_window_root()
            && runtime_state.coordinator_chain.may_have_single_leaf()
        {
            match self.try_measure_single_leaf(
                (node_id, parts),
                runtime_state,
                prev_geometry,
                constraints,
            ) {
                Ok(measured) => return Ok(Some(measured)),
                Err(runtime_state) => runtime_state,
            }
        } else {
            runtime_state
        };
        let chain = runtime_state.coordinator_chain.cached_inputs();
        let child_states = if has_children {
            runtime_state.child_states()
        } else {
            ChildStates::EMPTY
        };
        let cleanup = PassCleanup(child_states);
        let direct_flex = has_children
            .then(|| direct_flex_measure(&runtime_state, &chain))
            .flatten();
        let mut pools =
            (has_children && direct_flex.is_none()).then(|| VecPools::acquire(&self.frame_arena));
        let _child_errors = has_children.then(|| self.child_error.enter());

        let start_revision = has_children.then(|| parts.cache().revision());
        let mut empty_placements = Vec::new();
        let placements = match pools.as_mut() {
            Some(pools) => &mut pools.placements,
            None => &mut empty_placements,
        };
        let measurement = self.measure_through_modifier_chain(
            MeasuredParent {
                node_id,
                parts,
                runtime_state: &runtime_state,
                child_states,
                start_revision,
                direct_flex,
            },
            prev_geometry,
            chain,
            constraints,
            placements,
        );
        if measurement.outcome == Outcome::Discarded {
            self.discard_layout_measure(
                (node_id, parts, &runtime_state),
                child_states,
                prev_geometry,
                measurement.inner_size,
            );
            cleanup.disarm();
            return match self.child_error.take() {
                Some(err) => Err(err),
                None => Ok(None),
            };
        }
        cleanup.disarm();
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        let moved_coordinators = runtime_state.take_moved_coordinators();
        drop(runtime_state);
        if moved_coordinators && prev_geometry.0 == measurement.size {
            layout_state.note_geometry_change(node_id, &self.context);
        }
        Ok(Some(self.store_measurement(
            (node_id, parts),
            prev_geometry.1,
            constraints,
            &measurement,
        )))
    }

    #[cold]
    #[inline(never)]
    fn measure_single_leaf_node(
        &self,
        node_id: NodeId,
        leaf_node: &std::cell::RefCell<dyn ModifierNode>,
        constraints: Constraints,
        hold_request: LeafHoldRequest,
    ) -> Option<LeafMeasure> {
        let measure_leaf = ONE_LEAF_MEASURE.get().copied()?;
        let borrowed = leaf_node.try_borrow().ok()?;
        let _reading = self.context.measure_reads.reading(node_id);
        measure_leaf(&*borrowed, constraints, hold_request)
    }

    fn try_measure_single_leaf<'a>(
        &self,
        (node_id, parts): (NodeId, &LayoutParts),
        runtime_state: std::cell::Ref<'a, LayoutRuntimeState>,
        prev_geometry: (Size, Point),
        constraints: Constraints,
    ) -> Result<MeasuredNode, std::cell::Ref<'a, LayoutRuntimeState>> {
        let Some(single_leaf) = runtime_state.coordinator_chain.single_leaf() else {
            return Err(runtime_state);
        };
        let hold_request = match parts.cache().hold_demand(constraints) {
            HoldDemand::Skip => LeafHoldRequest::Skip,
            HoldDemand::Once => LeafHoldRequest::IfUnchanged,
            HoldDemand::Retry => LeafHoldRequest::Compute,
        };
        let leaf = match single_leaf {
            super::coordinator_node::SingleLeaf::TextSlab(handle) => {
                let Ok(borrowed) = handle.try_borrow_node() else {
                    return Err(runtime_state);
                };
                let _reading = self.context.measure_reads.reading(node_id);
                Some(borrowed.measure_text_node_in(Some(&self.context), constraints, hold_request))
            }
            super::coordinator_node::SingleLeaf::Node(leaf_node) => {
                self.measure_single_leaf_node(node_id, leaf_node, constraints, hold_request)
            }
        };
        let Some(leaf) = leaf else {
            return Err(runtime_state);
        };
        let moved_coordinators = runtime_state
            .coordinator_chain
            .note_single_leaf_geometry(prev_geometry, leaf.size);
        drop(runtime_state);
        let layout_state = parts.layout_state();
        layout_state.set_places_children_with_z_index(false);
        if moved_coordinators && prev_geometry.0 == leaf.size {
            layout_state.note_geometry_change(node_id, &self.context);
        }
        layout_state.set_size(Some(node_id), leaf.size, &self.context);
        if prev_geometry.1 != Point::default() {
            layout_state.set_content_offset(Some(node_id), Point::default());
        }
        let mut measured = MeasuredNode {
            size: leaf.size,
            offset: Point::default(),
            alignment_lines: leaf.alignment_lines,
            own_size: OwnSize::AsSeen,
        };
        self.complete_lines(node_id, parts, &mut measured);
        parts.cache().store_held_measurement(
            constraints,
            &measured,
            MeasuredHold {
                hold: leaf.hold,
                alone: false,
            },
            false,
        );
        Ok(measured)
    }

    #[inline]
    fn store_measurement(
        &self,
        (node_id, parts): (NodeId, &LayoutParts),
        prev_offset: Point,
        constraints: Constraints,
        measurement: &ModifierChainMeasurement,
    ) -> MeasuredNode {
        let (layout_state, cache) = (parts.layout_state(), parts.cache());
        layout_state.set_size(Some(node_id), measurement.size, &self.context);
        if prev_offset != measurement.content_offset {
            layout_state.set_content_offset(Some(node_id), measurement.content_offset);
        }
        let mut measured = measurement.measured_node();
        self.complete_lines(node_id, parts, &mut measured);
        cache.store_held_measurement(
            constraints,
            &measured,
            measurement.hold,
            measurement.ignores_child_sizes,
        );
        self.mark_invalidations(node_id, measurement.invalidations);
        measured
    }

    #[cold]
    #[inline(never)]
    fn discard_layout_measure(
        &self,
        (node_id, parts, runtime_state): (NodeId, &LayoutParts, &LayoutRuntimeState),
        child_states: ChildStates<'_>,
        prev_geometry: (Size, Point),
        inner_size: Option<Size>,
    ) {
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            prev_geometry,
            inner_size,
        );
        child_states.for_each(|child| {
            child.record().clear_pass_flags();
        });
        if runtime_state.take_moved_coordinators() {
            parts
                .layout_state()
                .note_geometry_change(node_id, &self.context);
        }
    }

    fn measure_through_modifier_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        prev_geometry: (Size, Point),
        chain: ModifierChainInputs,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let MeasuredParent {
            node_id,
            runtime_state,
            child_states,
            ..
        } = parent;
        let _reading = self.context.measure_reads.reading(node_id);
        let hold_demand = parent.parts.cache().hold_demand(constraints);

        if !chain.uses_chain {
            let mut measurement = self.measure_without_modifier_chain(
                parent,
                (chain, constraints, hold_demand),
                placements,
            );
            if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem
                && let Some(centered) = self.center_node(
                    node_id,
                    measurement.size,
                    constraints,
                    chain.density.density(),
                )
            {
                measurement.center(centered);
            }
            return measurement;
        }

        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_list = ChildMeasurableList::new(child_states, self, ChildPass::Measure);
        let children = child_list.measurables(&chain);

        if runtime_state.coordinator_chain.is_direct() {
            return self.measure_through_direct_chain(
                parent,
                children,
                &scope,
                (chain, constraints, hold_demand),
                placements,
            );
        }

        self.measure_through_non_direct_chain(
            parent,
            children,
            &scope,
            prev_geometry,
            (chain, constraints, hold_demand),
            placements,
        )
    }

    // Out of line so `Direct` and `Bypass` nodes in `measure_changed_layout_parts`
    // keep their exact register layout while general chains stay out of the hot frame.
    #[inline(never)]
    fn measure_through_non_direct_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        prev_geometry: (Size, Point),
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let mut measurement = measure_through_general_chain(
            (self, parent),
            children,
            scope,
            (chain, constraints, hold_demand),
            prev_geometry,
            &mut *placements,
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
            measurement.center(centered);
        }
        let placements = ChildPlacements::new(placements);
        measurement.outcome = self.settle_children(parent, placements, ReadIntrinsicsCarry::Fresh);
        measurement
    }

    // Places the children where the measure put them, once a measure. One
    // that does not stand places nothing.
    #[inline]
    fn settle_children(
        &self,
        parent: MeasuredParent<'_>,
        placements: ChildPlacements<'_>,
        carry: ReadIntrinsicsCarry,
    ) -> Outcome {
        let Some(start_revision) = parent.start_revision else {
            parent
                .parts
                .layout_state()
                .set_places_children_with_z_index(false);
            return Outcome::Stands;
        };
        if self.child_error.is_set() || parent.parts.cache().revision() != start_revision {
            return Outcome::Discarded;
        }
        LayoutRuntimeState::settle_children(
            parent.child_states,
            (parent.node_id, parent.parts),
            self,
            placements,
            carry,
        );
        Outcome::Stands
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn try_measure_direct_flex(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        constraints: Constraints,
        ask_hold: AskHold,
        carry: ReadIntrinsicsCarry,
    ) -> Option<DirectFlexMeasurement> {
        let measure_flex = parent.direct_flex?;
        let flex = parent.runtime_state.flex_measure_policy()?;
        let start_revision = parent.start_revision?;
        let direct = DirectFlexParent {
            parent_id: parent.node_id,
            parent_parts: parent.parts,
            children: parent.child_states,
            pass: self,
            start_revision,
            read_mask: carry.flag_mask(),
        };
        Some(measure_flex(flex, &direct, constraints, ask_hold))
    }

    fn measure_through_direct_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let runtime_state = parent.runtime_state;
        let coordinators = &runtime_state.coordinator_chain;
        let policy = runtime_state.measure_policy();
        let density = cranpose_ui_layout::MeasureScope::density(scope);
        let initial_held = if hold_demand == HoldDemand::Skip {
            HeldLinks::None
        } else {
            HeldLinks::AllAndPolicy
        };
        let leaf = DirectIntrinsicLeaf::Policy {
            policy,
            measurables: children,
            cache: parent.parts.cache(),
            pass: self,
        };
        let entry = coordinators.enter_direct(constraints, density, initial_held, &leaf);
        let (inner_size, alignment_lines, hold, ignores_child_sizes, outcome) = if let Some(
            measured,
        ) = self
            .try_measure_direct_flex(
                parent,
                entry.inner,
                entry.asks_policy_hold(),
                entry.read_intrinsics_carry(),
            ) {
            (
                measured.size,
                AlignmentLines::default(),
                measured.hold,
                false,
                measured.outcome,
            )
        } else {
            let mut hold = None;
            // Asked once: only the node of a text answers with no hold at first,
            // and a direct chain has none.
            let inner = if entry.asks_policy_hold() == AskHold::Compute {
                policy.measure_into_with_hold(scope, children, entry.inner, placements, &mut hold)
            } else {
                policy.measure_into(scope, children, entry.inner, placements)
            };
            let ignores_child_sizes =
                policy_ignores_child_sizes(runtime_state, policy, children, entry.inner);
            let outcome = self.settle_children(
                parent,
                ChildPlacements::new(placements),
                entry.read_intrinsics_carry(),
            );
            (
                inner.size,
                inner.alignment_lines,
                hold,
                ignores_child_sizes,
                outcome,
            )
        };
        let mut measure = DirectMeasure::of_policy(inner_size, alignment_lines, hold);
        if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem {
            measure.center_on(entry.inner, density);
        }
        coordinators.exit_direct(&entry, &mut measure);
        ModifierChainMeasurement {
            size: measure.size,
            seen_size: measure.size,
            inner_size: Some(inner_size),
            alignment_lines: measure.alignment_lines,
            content_offset: Point {
                x: measure.content_offset.x - chain.offset.x,
                y: measure.content_offset.y - chain.offset.y,
            },
            offset: chain.offset,
            own_size: OwnSize::AsSeen,
            hold: MeasuredHold {
                hold: measure.hold,
                alone: entry.is_alone(),
            },
            ignores_child_sizes,
            invalidations: 0,
            outcome,
        }
    }

    fn measure_without_modifier_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let ask_hold = if hold_demand == HoldDemand::Skip {
            AskHold::Skip
        } else {
            AskHold::Compute
        };
        let (size, alignment_lines, hold, ignores_child_sizes, outcome) = if let Some(measured) =
            self.try_measure_direct_flex(parent, constraints, ask_hold, ReadIntrinsicsCarry::Fresh)
        {
            (
                measured.size,
                AlignmentLines::default(),
                measured.hold,
                false,
                measured.outcome,
            )
        } else {
            let scope = crate::density::DensityMeasureScope::new(chain.density);
            let child_list =
                ChildMeasurableList::new(parent.child_states, self, ChildPass::Measure);
            let children = child_list.measurables(&chain);
            let runtime_state = parent.runtime_state;
            let policy = runtime_state.measure_policy();
            let mut hold = None;
            let measurement = if ask_hold == AskHold::Skip {
                policy.measure_into(&scope, children, constraints, placements)
            } else {
                policy.measure_into_with_hold(&scope, children, constraints, placements, &mut hold)
            };
            let ignores_child_sizes =
                policy_ignores_child_sizes(runtime_state, policy, children, constraints);
            let outcome = self.settle_children(
                parent,
                ChildPlacements::new(placements),
                ReadIntrinsicsCarry::Fresh,
            );
            (
                measurement.size,
                measurement.alignment_lines,
                hold,
                ignores_child_sizes,
                outcome,
            )
        };
        ModifierChainMeasurement {
            size,
            seen_size: size,
            inner_size: None,
            alignment_lines,
            content_offset: Point::default(),
            offset: chain.offset,
            own_size: OwnSize::AsSeen,
            hold: MeasuredHold { hold, alone: false },
            ignores_child_sizes,
            invalidations: 0,
            outcome,
        }
    }

    // Where a node of `size` that breaks its `constraints` stands on the size
    // that its parent sees.
    #[inline]
    pub(super) fn center_node(
        &self,
        node_id: NodeId,
        size: Size,
        constraints: Constraints,
        density: f32,
    ) -> Option<Centered> {
        let centered = Centered::of(size, constraints, density)?;
        Some(self.center_broken_node(node_id, centered))
    }

    // Meshes stand in the frame of their node: a picture that is larger than
    // its place must not move them.
    #[cold]
    #[inline(never)]
    fn center_broken_node(&self, node_id: NodeId, mut centered: Centered) -> Centered {
        if let Ok(applier) = self.applier.try_borrow()
            && live_layout_node(&applier, node_id).is_some_and(|node| node.draws_on_mesh())
        {
            centered.offset = Point::default();
        }
        centered
    }

    // Marks the node `node_id` with what its modifier chain invalidated while
    // it measured.
    #[inline]
    pub(super) fn mark_invalidations(&self, node_id: NodeId, invalidations: u8) {
        if invalidations != 0 {
            self.mark_invalidations_slow(node_id, invalidations);
        }
    }

    #[inline(never)]
    fn mark_invalidations_slow(&self, node_id: NodeId, invalidations: u8) {
        self.with_applier_result(|applier| {
            let Ok(node) = applier.get_mut(node_id) else {
                return Ok(());
            };
            let any = node.as_any_mut();
            if let Some(layout_node) = any.downcast_mut::<LayoutNode>() {
                if invalidations & LayoutNodeContext::LAYOUT_BIT != 0 {
                    layout_node.mark_needs_measure();
                }
                if invalidations & LayoutNodeContext::DRAW_BIT != 0 {
                    layout_node.mark_needs_redraw();
                }
                if invalidations & LayoutNodeContext::SEMANTICS_BIT != 0 {
                    layout_node.mark_needs_semantics();
                }
                if invalidations & LayoutNodeContext::POINTER_INPUT_BIT != 0 {
                    layout_node.mark_needs_pointer_pass();
                }
                if invalidations & LayoutNodeContext::FOCUS_BIT != 0 {
                    layout_node.mark_needs_focus_sync();
                }
            } else if let Some(subcompose) =
                any.downcast_mut::<crate::subcompose_layout::SubcomposeLayoutNode>()
            {
                if invalidations & LayoutNodeContext::LAYOUT_BIT != 0 {
                    subcompose.mark_needs_measure();
                }
                if invalidations & LayoutNodeContext::DRAW_BIT != 0 {
                    subcompose.mark_needs_redraw();
                }
                if invalidations & LayoutNodeContext::SEMANTICS_BIT != 0 {
                    subcompose.mark_needs_semantics();
                }
                if invalidations & LayoutNodeContext::POINTER_INPUT_BIT != 0 {
                    subcompose.mark_needs_pointer_pass();
                }
                if invalidations & LayoutNodeContext::FOCUS_BIT != 0 {
                    subcompose.mark_needs_focus_sync();
                }
            }
            Ok(())
        })
        .ok();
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
) -> ModifierChainMeasurement {
    let coordinators = &parent.runtime_state.coordinator_chain;
    let policy = parent.runtime_state.measure_policy();
    let trace = ChainMeasureTrace::default();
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
        hold: if chain.window_root || hold_demand == HoldDemand::Skip {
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
                if held.hold.is_some()
                    || !std::mem::take(&mut first)
                    || hold_demand != HoldDemand::Retry
                {
                    break held;
                }
            }
        },
        ignores_child_sizes: !chain.window_root
            && !children.is_empty()
            && coordinators.ignores_child_sizes(parent.runtime_state, policy, children, &trace),
        invalidations,
        outcome: Outcome::Stands,
    }
}
