//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::rc::Rc;

use cranpose_core::{Applier, NodeError, NodeId};
use cranpose_ui_layout::{AlignmentLines, Constraints, MeasurableList, Measurables, Placement};

use super::{
    CacheQuery, LayoutBuilderState, LayoutNodeContext, LayoutNodeVisit, LayoutRuntimeState,
    MeasuredNode, ModifierChainInputs, OwnSize,
    apparent_size::{AnsweredSizes, Centered},
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    coordinator_node::{CoordinatorNodes, DirectLayoutKind, DirectPair},
    direct_chain::{AskHold, DirectIntrinsicLeaf, DirectMeasure, HeldLinks, enter_link},
    frame_layout_arena::VecPools,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{ChildPass, ChildPlacements, DeferredParentDataDrop},
    live_layout_node::live_layout_node,
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{HoldDemand, LayoutNode, LayoutParts, MeasuredHold},
};

// A node as its measure reaches it.
#[derive(Clone, Copy)]
struct MeasuredParent<'a> {
    node_id: NodeId,
    parts: &'a Rc<LayoutParts>,
    runtime_state: &'a LayoutRuntimeState,
    // The revision of the node's cache as the measure started. `None` for a
    // node with no children.
    start_revision: Option<u32>,
}

// Whether a measure stands, with its children settled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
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

// Clears per-pass flags on children if a child measure panics and unwinds
// before `settle_children` or `discard_layout_measure` runs.
struct PassCleanup<'a>(&'a [Rc<LayoutParts>]);

enum DirectInlineLinks<'a> {
    None,
    One {
        kind: DirectLayoutKind,
        words: &'a [u32; cranpose_foundation::PLAIN_WORDS_MAX],
    },
    Two {
        pair: &'a DirectPair,
        mid: Constraints,
        links: [(
            DirectLayoutKind,
            [u32; cranpose_foundation::PLAIN_WORDS_MAX],
        ); 2],
    },
}

impl<'a> DirectInlineLinks<'a> {
    fn enter(
        nodes: &'a CoordinatorNodes,
        constraints: Constraints,
        density: f32,
        initial_held: HeldLinks,
        leaf: DirectIntrinsicLeaf<'_>,
    ) -> (Self, Constraints, HeldLinks) {
        match nodes {
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                let (inner, stop) =
                    enter_link(*kind, words, constraints, density, (nodes, 1, leaf));
                (
                    Self::One { kind: *kind, words },
                    inner,
                    initial_held.step(0, stop),
                )
            }
            CoordinatorNodes::TwoDirect(pair) => {
                let (k0, w0) = pair.unpack(0);
                let (mid, stop0) = enter_link(k0, &w0, constraints, density, (nodes, 1, leaf));
                let held = initial_held.step(0, stop0);
                let (k1, w1) = pair.unpack(1);
                let (inner, stop1) = enter_link(k1, &w1, mid, density, (nodes, 2, leaf));
                (
                    Self::Two {
                        pair,
                        mid,
                        links: [(k0, w0), (k1, w1)],
                    },
                    inner,
                    held.step(1, stop1),
                )
            }
            _ => (Self::None, constraints, initial_held),
        }
    }

    fn leave(
        self,
        measure: &mut DirectMeasure,
        coordinators: &super::coordinator_chain::CoordinatorChain,
        (outer, inner): (&Constraints, &Constraints),
        (held, density): (HeldLinks, f32),
    ) {
        match self {
            Self::One { kind, words } => {
                measure.leave_link((kind, words), (outer, inner), (held.asks(0), density));
            }
            Self::Two {
                pair,
                mid,
                links: [(k0, w0), (k1, w1)],
            } => {
                measure.leave_link((k1, &w1), (&mid, inner), (held.asks(1), density));
                if pair.inner_measured_size().replace(measure.size) != measure.size {
                    coordinators.note_moved();
                }
                measure.leave_link((k0, &w0), (outer, &mid), (held.asks(0), density));
            }
            Self::None => {}
        }
    }
}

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
        self.0 = &[];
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
fn clear_child_pass_flags(children: &[Rc<LayoutParts>]) {
    for child in children {
        child.record().clear_pass_flags();
    }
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
        let (applier, parts) = loop {
            let Ok(mut applier) = self.applier.try_borrow() else {
                return Ok(None);
            };
            match applier.with_node::<LayoutNode, _>(node_id, |node| {
                self.visit_layout_node(node, constraints, query)
            }) {
                Ok(LayoutNodeVisit::Measure(parts)) => break (applier, parts),
                Ok(LayoutNodeVisit::Cached(measured)) => return Ok(Some(measured)),
                Ok(LayoutNodeVisit::Keep(node)) => {
                    drop(applier);
                    if let Some(kept) = self.keep_measurement(constraints, node)? {
                        return Ok(Some(kept));
                    }
                    query = CacheQuery::Reuse;
                }
                Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => return Ok(None),
                Err(err) => return Err(err),
            }
        };
        if parts.cache().children_dirty() {
            let mut dropped_parent_data = DeferredParentDataDrop::default();
            self.sync_layout_children(&applier, (node_id, &parts), &mut dropped_parent_data);
            drop(applier);
            dropped_parent_data.finish();
        } else {
            drop(applier);
        }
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
        let chain = runtime_state.coordinator_chain.cached_inputs(self);
        let has_children = runtime_state.children.is_some();
        let cleanup = PassCleanup(runtime_state.child_states());
        let mut pools = has_children.then(|| VecPools::acquire(&self.frame_arena));
        let _child_errors = has_children.then(|| self.child_error.enter());

        let start_revision = has_children.then(|| parts.cache().revision());
        let mut empty_placements = Vec::new();
        let placements = match pools.as_mut() {
            Some(pools) => &mut pools.placements,
            None => &mut empty_placements,
        };
        let layout_state = parts.layout_state();
        let prev_geometry = (layout_state.size(), layout_state.content_offset());
        let measurement = self.measure_through_modifier_chain(
            MeasuredParent {
                node_id,
                parts,
                runtime_state: &runtime_state,
                start_revision,
            },
            prev_geometry,
            chain,
            constraints,
            placements,
        );
        if measurement.outcome == Outcome::Discarded {
            self.discard_layout_measure(
                (node_id, parts, &runtime_state),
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
            constraints,
            &measurement,
        )))
    }

    #[inline]
    fn store_measurement(
        &self,
        (node_id, parts): (NodeId, &LayoutParts),
        constraints: Constraints,
        measurement: &ModifierChainMeasurement,
    ) -> MeasuredNode {
        let (layout_state, cache) = (parts.layout_state(), parts.cache());
        layout_state.set_size(Some(node_id), measurement.size, &self.context);
        layout_state.set_content_offset(Some(node_id), measurement.content_offset);
        let mut measured = measurement.measured_node();
        self.complete_lines(node_id, parts, &mut measured);
        cache.store_held_measurement(
            constraints,
            &measured,
            measurement.hold,
            measurement.ignores_child_sizes,
        );
        cache.clear_measure_and_layout_dirt();
        self.mark_invalidations(node_id, measurement.invalidations);
        measured
    }

    #[cold]
    #[inline(never)]
    fn discard_layout_measure(
        &self,
        (node_id, parts, runtime_state): (NodeId, &LayoutParts, &LayoutRuntimeState),
        prev_geometry: (Size, Point),
        inner_size: Option<Size>,
    ) {
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            prev_geometry,
            inner_size,
        );
        for child in runtime_state.child_states() {
            child.record().clear_pass_flags();
        }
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
            ..
        } = parent;
        let _reading = self.context.measure_reads.reading(node_id);
        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_states = runtime_state.child_states();
        let child_list = ChildMeasurableList::new(child_states, self, ChildPass::Measure);
        let children = child_list.measurables(&chain);
        let hold_demand = parent.parts.cache().hold_demand(constraints);

        if !chain.uses_chain {
            let mut measurement = self.measure_without_modifier_chain(
                parent,
                &scope,
                children,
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

        if runtime_state.coordinator_chain.is_direct() {
            return self.measure_through_direct_chain(
                parent,
                children,
                &scope,
                (chain, constraints, hold_demand),
                placements,
            );
        }

        let mut measurement = measure_through_general_chain(
            (self, parent),
            children,
            &scope,
            (chain, constraints, hold_demand),
            prev_geometry,
            &mut *placements,
        );
        // The window root node is a layout modifier that no direct chain
        // holds, so a window root measures here.
        if chain.window_root {
            place_popup_layer(&child_list, &measurement, placements);
            measurement.seen_size = Size::default();
            measurement.own_size = OwnSize::InLayoutState;
            measurement.alignment_lines = AlignmentLines::default();
        } else if let Some(centered) = self.center_node(
            node_id,
            measurement.size,
            constraints,
            chain.density.density(),
        ) {
            measurement.center(centered);
        }
        let placements = ChildPlacements::new(placements, Some(&self.frame_arena));
        measurement.outcome = self.settle_children(parent, placements);
        measurement
    }

    // Places the children where the measure put them, once a measure. One
    // that does not stand places nothing.
    #[inline]
    fn settle_children(
        &self,
        parent: MeasuredParent<'_>,
        placements: ChildPlacements<'_>,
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
        parent
            .runtime_state
            .settle_children((parent.node_id, parent.parts), self, placements);
        Outcome::Stands
    }

    fn measure_direct_leaf(
        &self,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        (inner_constraints, ask_hold): (Constraints, AskHold),
        placements: &mut Vec<Placement>,
    ) -> (DirectMeasure, Size, bool, Outcome) {
        let runtime_state = parent.runtime_state;
        let policy = runtime_state.measure_policy();
        let inner = policy.measure_into(scope, children, inner_constraints, placements);
        // Asked once: only the node of a text answers with no hold at first,
        // and a direct chain has none.
        let hold = if ask_hold == AskHold::Compute {
            policy.measure_hold(children, inner_constraints, inner.size)
        } else {
            None
        };
        let ignores_child_sizes =
            policy_ignores_child_sizes(runtime_state, policy, children, inner_constraints);
        let placements = ChildPlacements::new(placements, Some(&self.frame_arena));
        let outcome = self.settle_children(parent, placements);
        let mut measure = DirectMeasure::of_policy(inner.size, inner.alignment_lines, hold);
        if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem {
            measure.center_on(
                inner_constraints,
                cranpose_ui_layout::MeasureScope::density(scope),
            );
        }
        (measure, inner.size, ignores_child_sizes, outcome)
    }

    #[inline(never)]
    fn measure_direct_many(
        &self,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        (constraints, density, initial_held, leaf): (
            Constraints,
            f32,
            HeldLinks,
            DirectIntrinsicLeaf<'_>,
        ),
        placements: &mut Vec<Placement>,
    ) -> (DirectMeasure, Size, bool, bool, Outcome) {
        let coordinators = &parent.runtime_state.coordinator_chain;
        let entry = coordinators.enter_direct(constraints, density, initial_held, leaf);
        let (mut measure, inner_size, ignores_child_sizes, outcome) = self.measure_direct_leaf(
            parent,
            children,
            scope,
            (entry.inner, entry.asks_policy_hold()),
            placements,
        );
        coordinators.exit_direct(&entry, &mut measure);
        (
            measure,
            inner_size,
            entry.is_alone(),
            ignores_child_sizes,
            outcome,
        )
    }

    fn measure_through_direct_chain(
        &self,
        parent: MeasuredParent<'_>,
        children: Measurables<'_>,
        scope: &crate::density::DensityMeasureScope,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let runtime_state = parent.runtime_state;
        let coordinators = &runtime_state.coordinator_chain;
        let density = cranpose_ui_layout::MeasureScope::density(scope);
        let leaf = DirectIntrinsicLeaf::Policy {
            policy: runtime_state.measure_policy(),
            measurables: children,
        };
        let nodes = coordinators.direct_nodes();
        let initial_held = if hold_demand == HoldDemand::Skip {
            HeldLinks::None
        } else {
            HeldLinks::AllAndPolicy
        };
        let (measure, inner_size, alone, ignores_child_sizes, outcome) =
            if matches!(nodes, CoordinatorNodes::Many(_)) {
                self.measure_direct_many(
                    parent,
                    children,
                    scope,
                    (constraints, density, initial_held, leaf),
                    placements,
                )
            } else {
                let (saved, inner, held) =
                    DirectInlineLinks::enter(nodes, constraints, density, initial_held, leaf);
                let (mut measure, inner_size, ignores_child_sizes, outcome) = self
                    .measure_direct_leaf(
                        parent,
                        children,
                        scope,
                        (inner, held.asks_policy()),
                        placements,
                    );
                saved.leave(
                    &mut measure,
                    coordinators,
                    (&constraints, &inner),
                    (held, density),
                );
                (
                    measure,
                    inner_size,
                    held.is_alone(),
                    ignores_child_sizes,
                    outcome,
                )
            };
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
                alone,
            },
            ignores_child_sizes,
            invalidations: 0,
            outcome,
        }
    }

    fn measure_without_modifier_chain(
        &self,
        parent: MeasuredParent<'_>,
        scope: &crate::density::DensityMeasureScope,
        children: Measurables<'_>,
        (chain, constraints, hold_demand): (ModifierChainInputs, Constraints, HoldDemand),
        placements: &mut Vec<Placement>,
    ) -> ModifierChainMeasurement {
        let runtime_state = parent.runtime_state;
        let policy = runtime_state.measure_policy();
        let measurement = policy.measure_into(scope, children, constraints, placements);
        let hold = if hold_demand == HoldDemand::Skip {
            None
        } else {
            policy.measure_hold(children, constraints, measurement.size)
        };
        let ignores_child_sizes =
            policy_ignores_child_sizes(runtime_state, policy, children, constraints);
        let placements = ChildPlacements::new(placements, Some(&self.frame_arena));
        let outcome = self.settle_children(parent, placements);
        ModifierChainMeasurement {
            size: measurement.size,
            seen_size: measurement.size,
            inner_size: None,
            alignment_lines: measurement.alignment_lines,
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
    let mut frame = CoordinatorFrame::new(pass, policy, scope, children);
    frame.trace_to(&trace);
    let (measured, alignment_lines) = pass.with_open_chain(parent.node_id, placements, || {
        coordinators.measure(&frame, constraints)
    });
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
