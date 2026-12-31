//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::{rc::Rc, sync::OnceLock};

use cranpose_core::{Applier, NodeError, NodeId};
use cranpose_ui_layout::{AlignmentLines, Constraints, MeasurableList, Measurables, Placement};

#[path = "direct_flex_measure.rs"]
mod direct_flex_measure;
#[path = "leaf_measure.rs"]
mod leaf_measure;
pub(crate) use leaf_measure::{LeafHoldRequest, LeafMeasure, register_one_leaf_measure};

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
    widgets::nodes::{
        HoldDemand, LayoutNode, LayoutParts, MeasuredHold, layout_cells::MeasuredGeometryCommit,
    },
};

pub(crate) type DirectFlexMeasureFn = fn(
    &FlexMeasurePolicy,
    &DirectFlexParent<'_>,
    Constraints,
    AskHold,
    &mut MeasuredHold,
) -> DirectFlexMeasurement;

// Populated once a `FlexMeasurePolicy` is constructed, keeping a static link
// edge to direct flex layout out of binaries (such as one-text web pages) that
// construct none.
static DIRECT_FLEX_MEASURE: OnceLock<DirectFlexMeasureFn> = OnceLock::new();

#[inline]
pub(in crate::layout) fn register_direct_flex_measure(measure: DirectFlexMeasureFn) {
    if DIRECT_FLEX_MEASURE.get().is_none() {
        init_direct_flex_measure(measure);
    }
}

#[cold]
#[inline(never)]
fn init_direct_flex_measure(measure: DirectFlexMeasureFn) {
    let _existing = DIRECT_FLEX_MEASURE.get_or_init(|| measure);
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
    fn center(&mut self, centered: Centered, out_hold: &mut MeasuredHold) {
        let node = self.measured_node().centered(centered);
        self.seen_size = node.size;
        self.offset = node.offset;
        self.alignment_lines = node.alignment_lines;
        self.own_size = node.own_size;
        *out_hold = MeasuredHold::default();
    }

    #[inline]
    fn from_direct_measure(
        measure: &DirectMeasure<'_>,
        inner_size: Size,
        chain_offset: Point,
        outcome: Outcome,
    ) -> Self {
        Self {
            size: measure.size,
            seen_size: measure.size,
            inner_size: Some(inner_size),
            alignment_lines: measure.alignment_lines,
            content_offset: Point {
                x: measure.content_offset.x - chain_offset.x,
                y: measure.content_offset.y - chain_offset.y,
            },
            offset: chain_offset,
            own_size: OwnSize::AsSeen,
            ignores_child_sizes: false,
            invalidations: 0,
            outcome,
        }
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
fn direct_flex_measure_fn(
    runtime_state: &LayoutRuntimeState,
    chain: &ModifierChainInputs,
) -> Option<DirectFlexMeasureFn> {
    if chain.window_root || (chain.uses_chain && !runtime_state.coordinator_chain.is_direct()) {
        return None;
    }
    runtime_state.flex_measure_policy()?;
    DIRECT_FLEX_MEASURE.get().copied()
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
    fn disarm(self) {
        std::mem::forget(self);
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
        self.measure_changed_layout_parts_node(node_id, &parts, constraints)
            .map(Some)
    }

    #[inline]
    pub(super) fn measure_changed_layout_parts_node(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
        constraints: Constraints,
    ) -> Result<MeasuredNode, NodeError> {
        let size = self
            .measure_changed_layout_parts(node_id, parts, constraints)
            .map_err(|err| *err)?;
        Ok(parts.held_measurement().unwrap_or_else(|| MeasuredNode {
            size,
            offset: Point::default(),
            alignment_lines: AlignmentLines::default(),
            own_size: OwnSize::AsSeen,
        }))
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
    ) -> Result<Size, Box<NodeError>> {
        let runtime_state = parts.runtime_state();
        match self.measure_borrowed_parts(node_id, parts, runtime_state.borrow(), constraints)? {
            Some(size) => Ok(size),
            None => self.retry_invalidated_layout_node(node_id, constraints, Rc::clone(parts)),
        }
    }

    // `None` when the node was invalidated in its own measure. The borrow of
    // its state has ended by then.
    #[inline]
    fn measure_borrowed_parts(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
        runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
        constraints: Constraints,
    ) -> Result<Option<Size>, Box<NodeError>> {
        let layout_state = parts.layout_state();
        let prev_geometry = (layout_state.size(), layout_state.content_offset());
        let general =
            runtime_state.has_children() || runtime_state.coordinator_chain.is_window_root();
        let measured = if general {
            Err(runtime_state)
        } else {
            leaf_measure::try_measure_leaf(
                self,
                (node_id, parts),
                runtime_state,
                prev_geometry,
                constraints,
            )
        };
        match measured {
            Ok(size) => Ok(Some(size)),
            Err(runtime_state) => self.run_layout_parts_measure(
                (node_id, parts),
                runtime_state,
                prev_geometry,
                constraints,
            ),
        }
    }

    #[cold]
    #[inline(never)]
    fn retry_invalidated_layout_node(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        parts: Rc<LayoutParts>,
    ) -> Result<Size, Box<NodeError>> {
        let Some(prev) = crate::thread_state::cells(|cells| {
            if cells.retrying_invalidated_layout.get() == Some(node_id) {
                return None;
            }
            Some(cells.retrying_invalidated_layout.replace(Some(node_id)))
        }) else {
            return Ok(parts.held_measurement().map_or_else(
                || {
                    parts
                        .layout_state()
                        .set_size(Some(node_id), Size::default(), &self.context);
                    Size::default()
                },
                |measured| measured.size,
            ));
        };
        drop(parts);
        let _guard = RetryInvalidatedGuard { prev };
        self.measure_node(node_id, constraints, CacheQuery::Reuse)
            .map(|measured| measured.size)
            .map_err(Box::new)
    }

    // Measures a non-leaf or non-fast-path node with one borrow of
    // `parts.runtime_state()` and stores the measurement in `parts`.
    // Out of line so fast-path leaf nodes avoid this stack frame.
    #[inline(never)]
    fn run_layout_parts_measure(
        self: &Rc<Self>,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
        prev_geometry: (Size, Point),
        constraints: Constraints,
    ) -> Result<Option<Size>, Box<NodeError>> {
        let has_children = runtime_state.has_children();
        let chain = runtime_state.coordinator_chain.cached_inputs();
        if has_children && let Some(measure_flex) = direct_flex_measure_fn(&runtime_state, &chain) {
            return direct_flex_measure::run_direct_flex_measure(
                self,
                (node_id, parts),
                runtime_state,
                measure_flex,
                chain,
                prev_geometry,
                constraints,
            );
        }
        self.run_general_layout_parts_measure(
            (node_id, parts),
            runtime_state,
            chain,
            prev_geometry,
            constraints,
        )
    }

    #[inline(never)]
    fn run_general_layout_parts_measure(
        self: &Rc<Self>,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
        chain: ModifierChainInputs,
        prev_geometry: (Size, Point),
        constraints: Constraints,
    ) -> Result<Option<Size>, Box<NodeError>> {
        let has_children = runtime_state.has_children();
        let _child_errors = has_children.then(|| self.child_error.enter());
        let mut hold = MeasuredHold::None;
        let measurement = {
            let child_states = if has_children {
                runtime_state.child_states()
            } else {
                ChildStates::EMPTY
            };
            let cleanup = PassCleanup(child_states);
            let mut pools = has_children.then(|| VecPools::acquire(&self.frame_arena));
            let start_revision = has_children.then(|| parts.cache().revision());
            let m = self.measure_through_modifier_chain(
                MeasuredParent {
                    node_id,
                    parts,
                    runtime_state: &runtime_state,
                    child_states,
                    start_revision,
                },
                prev_geometry,
                chain,
                constraints,
                pools.as_mut().map(|pools| &mut pools.placements),
                &mut hold,
            );
            cleanup.disarm();
            m
        };
        self.finish_layout_parts_measure(
            (node_id, parts),
            runtime_state,
            prev_geometry,
            constraints,
            &measurement,
            &hold,
        )
    }

    #[inline]
    fn finish_layout_parts_measure(
        &self,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        runtime_state: std::cell::Ref<'_, LayoutRuntimeState>,
        prev_geometry: (Size, Point),
        constraints: Constraints,
        measurement: &ModifierChainMeasurement,
        hold: &MeasuredHold,
    ) -> Result<Option<Size>, Box<NodeError>> {
        if measurement.outcome == Outcome::Discarded {
            return self.finish_discarded_measure(
                (node_id, parts),
                &runtime_state,
                prev_geometry,
                measurement.inner_size,
            );
        }
        let geometry = runtime_state.coordinator_chain.finish_measured_geometry(
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        drop(runtime_state);
        Ok(Some(self.store_measurement(
            (node_id, parts),
            prev_geometry,
            geometry,
            constraints,
            measurement,
            hold,
        )))
    }

    #[cold]
    #[inline(never)]
    fn finish_discarded_measure(
        &self,
        (node_id, parts): (NodeId, &LayoutParts),
        runtime_state: &LayoutRuntimeState,
        prev_geometry: (Size, Point),
        inner_size: Option<Size>,
    ) -> Result<Option<Size>, Box<NodeError>> {
        let child_states = if runtime_state.has_children() {
            runtime_state.child_states()
        } else {
            ChildStates::EMPTY
        };
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            prev_geometry,
            inner_size,
        );
        child_states.for_each(|child| {
            child.record().clear_pass_flags();
        });
        parts.layout_state().clear_ordinal_one_fills_node();
        if runtime_state.take_moved_coordinators() {
            parts
                .layout_state()
                .note_geometry_change(node_id, &self.context);
        }
        match self.child_error.take() {
            Some(err) => Err(Box::new(err)),
            None => Ok(None),
        }
    }

    #[cold]
    #[inline(never)]
    fn set_changed_content_offset(
        layout_state: &crate::widgets::nodes::LayoutCells,
        node_id: NodeId,
        next_offset: Point,
    ) {
        layout_state.set_content_offset(Some(node_id), next_offset);
    }

    #[inline]
    fn store_measurement(
        &self,
        (node_id, parts): (NodeId, &LayoutParts),
        prev_geometry: (Size, Point),
        geometry: super::coordinator_chain::MeasuredGeometry,
        constraints: Constraints,
        measurement: &ModifierChainMeasurement,
        hold: &MeasuredHold,
    ) -> Size {
        let (layout_state, cache) = (parts.layout_state(), parts.cache());
        let prev_offset = prev_geometry.1;
        let next_offset = measurement.content_offset;
        if (prev_offset.x.to_bits()
            | prev_offset.y.to_bits()
            | next_offset.x.to_bits()
            | next_offset.y.to_bits())
            != 0
            && prev_offset != next_offset
        {
            Self::set_changed_content_offset(layout_state, node_id, next_offset);
        }
        layout_state.commit_measured_geometry(
            node_id,
            prev_geometry.0,
            measurement.size,
            MeasuredGeometryCommit {
                moved: geometry.moved,
                ordinal_one_fills: geometry.ordinal_one_fills,
                clear_z_placer: false,
            },
            &self.context,
        );
        let mut measured = measurement.measured_node();
        self.complete_lines(node_id, parts, &mut measured);
        cache.store_held_measurement(
            constraints,
            &measured,
            hold,
            measurement.ignores_child_sizes,
        );
        self.mark_invalidations(node_id, measurement.invalidations);
        measured.size
    }

    fn measure_through_modifier_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        prev_geometry: (Size, Point),
        chain: ModifierChainInputs,
        constraints: Constraints,
        placements: Option<&mut Vec<Placement>>,
        out_hold: &mut MeasuredHold,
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
                out_hold,
            );
            if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem
                && let Some(centered) = self.center_node(
                    node_id,
                    measurement.size,
                    constraints,
                    chain.density.density(),
                )
            {
                measurement.center(centered, out_hold);
            }
            return measurement;
        }

        if runtime_state.coordinator_chain.is_direct() {
            return self.measure_through_direct_chain(
                parent,
                (chain, constraints, hold_demand),
                placements,
                out_hold,
            );
        }

        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_list = ChildMeasurableList::new(child_states, self, ChildPass::Measure);
        let children = child_list.measurables(&chain);
        let mut fallback = Vec::new();
        let placements = placements.unwrap_or(&mut fallback);

        self.measure_through_non_direct_chain(
            parent,
            children,
            &scope,
            prev_geometry,
            (chain, constraints, hold_demand),
            (placements, out_hold),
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

    #[inline(never)]
    fn measure_policy_fallback(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        (chain, constraints): (ModifierChainInputs, Constraints),
        (ask_hold, carry): (AskHold, ReadIntrinsicsCarry),
        placements: Option<&mut Vec<Placement>>,
        out_hold: &mut MeasuredHold,
    ) -> (Size, AlignmentLines, bool, Outcome) {
        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_list = ChildMeasurableList::new(parent.child_states, self, ChildPass::Measure);
        let children = child_list.measurables(&chain);
        let mut fallback = Vec::new();
        let placements = placements.unwrap_or(&mut fallback);
        let runtime_state = parent.runtime_state;
        let policy = runtime_state.measure_policy();
        let mut policy_hold = None;
        let measurement = if ask_hold == AskHold::Compute {
            policy.measure_into_with_hold(
                &scope,
                children,
                constraints,
                placements,
                &mut policy_hold,
            )
        } else {
            policy.measure_into(&scope, children, constraints, placements)
        };
        let ignores_child_sizes =
            policy_ignores_child_sizes(runtime_state, policy, children, constraints);
        let outcome = self.settle_children(parent, ChildPlacements::new(placements), carry);
        *out_hold = MeasuredHold::from_option(policy_hold);
        (
            measurement.size,
            measurement.alignment_lines,
            ignores_child_sizes,
            outcome,
        )
    }

    fn measure_through_direct_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: Option<&mut Vec<Placement>>,
        out_hold: &mut MeasuredHold,
    ) -> ModifierChainMeasurement {
        let runtime_state = parent.runtime_state;
        let coordinators = &runtime_state.coordinator_chain;
        let policy = runtime_state.measure_policy();
        let density = chain.density.density();
        let initial_held = if hold_demand == HoldDemand::Skip {
            HeldLinks::None
        } else {
            HeldLinks::AllAndPolicy
        };
        let leaf = DirectIntrinsicLeaf::Policy {
            node_id: parent.node_id,
            policy,
            child_states: &parent.child_states,
            chain_inputs: &chain,
            cache: parent.parts.cache(),
            pass: self,
        };
        let entry = coordinators.enter_direct(constraints, density, initial_held, &leaf);
        let (inner_size, alignment_lines, ignores_child_sizes, outcome) = self
            .measure_policy_fallback(
                parent,
                (chain, entry.inner),
                (entry.asks_policy_hold(), entry.read_intrinsics_carry()),
                placements,
                out_hold,
            );
        let mut measure = DirectMeasure::of_policy(inner_size, alignment_lines, out_hold);
        if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem {
            measure.center_on(entry.inner, density);
        }
        coordinators.exit_direct(&entry, &mut measure);
        if entry.is_alone() {
            measure.hold.mark_alone();
        }
        let mut result = ModifierChainMeasurement::from_direct_measure(
            &measure,
            inner_size,
            chain.offset,
            outcome,
        );
        result.ignores_child_sizes = ignores_child_sizes;
        result
    }

    fn measure_without_modifier_chain(
        self: &Rc<Self>,
        parent: MeasuredParent<'_>,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: Option<&mut Vec<Placement>>,
        out_hold: &mut MeasuredHold,
    ) -> ModifierChainMeasurement {
        let ask_hold = if hold_demand == HoldDemand::Skip {
            AskHold::Skip
        } else {
            AskHold::Compute
        };
        let (size, alignment_lines, ignores_child_sizes, outcome) = self.measure_policy_fallback(
            parent,
            (chain, constraints),
            (ask_hold, ReadIntrinsicsCarry::Fresh),
            placements,
            out_hold,
        );
        ModifierChainMeasurement {
            size,
            seen_size: size,
            inner_size: None,
            alignment_lines,
            content_offset: Point::default(),
            offset: chain.offset,
            own_size: OwnSize::AsSeen,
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
    out_hold: &mut MeasuredHold,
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
    *out_hold = if chain.window_root || hold_demand == HoldDemand::Skip {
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
        ignores_child_sizes: !chain.window_root
            && !children.is_empty()
            && coordinators.ignores_child_sizes(parent.runtime_state, policy, children, &trace),
        invalidations,
        outcome: Outcome::Stands,
    }
}
