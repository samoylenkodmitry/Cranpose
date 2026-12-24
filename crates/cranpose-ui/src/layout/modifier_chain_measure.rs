//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::rc::Rc;

use cranpose_core::{Applier, ApplierGuard, MemoryApplier, NodeError, NodeId};
use cranpose_ui_layout::{Constraints, MeasurableList, Measurables, Placement};

use super::{
    CacheQuery, LayoutBuilderState, LayoutNodeContext, LayoutNodeMeasure, LayoutNodeVisit,
    LayoutRuntimeState, MeasuredNode, ModifierChainInputs, OwnSize,
    apparent_size::{AnsweredSizes, Centered},
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    direct_chain::{DirectMeasure, HeldLinks},
    inherited_alignment_lines,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{DeferredParentDataDrop, index_placements},
    live_layout_node::live_layout_node,
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{LayoutNode, LayoutParts, MeasuredHold},
};

struct ModifierChainMeasurement {
    // Of the node itself.
    size: Size,
    seen_size: Size,
    inner_size: Option<Size>,
    alignment_lines: cranpose_ui_layout::AlignmentLines,
    content_offset: Point,
    offset: Point,
    own_size: OwnSize,
    hold: MeasuredHold,
    ignores_child_sizes: bool,
    invalidations: u8,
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
        let (applier, measure) = loop {
            let Ok(mut applier) = self.applier.try_borrow() else {
                return Ok(None);
            };
            match applier.with_node::<LayoutNode, _>(node_id, |node| {
                self.visit_layout_node(node, constraints, query)
            }) {
                Ok(LayoutNodeVisit::Measure(measure)) => break (applier, measure),
                Ok(LayoutNodeVisit::Cached(measured)) => return Ok(Some(measured)),
                Ok(LayoutNodeVisit::Keep(node)) => {
                    drop(applier);
                    if let Some(kept) = self.keep_measurement(node_id, constraints, node)? {
                        return Ok(Some(kept));
                    }
                    query = CacheQuery::Reuse;
                }
                Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => return Ok(None),
                Err(err) => return Err(err),
            }
        };
        self.measure_changed_layout_node(applier, node_id, constraints, measure)
            .map(Some)
    }

    // Measures a layout node that `visit_layout_node` found changed, again
    // when the measure itself invalidated it. Out of line: a kept or cached
    // node, which most visits find, returns without the stack room and
    // registers of the measure.
    #[inline(never)]
    fn measure_changed_layout_node(
        self: &Rc<Self>,
        applier: ApplierGuard<'_, MemoryApplier>,
        node_id: NodeId,
        constraints: Constraints,
        LayoutNodeMeasure {
            parts,
            chain,
            pools,
        }: LayoutNodeMeasure<'_>,
    ) -> Result<MeasuredNode, NodeError> {
        match self.run_layout_node_measure(applier, (node_id, &parts), chain, constraints, pools)? {
            Some(measured) => Ok(measured),
            None => self.retry_invalidated_layout_node(node_id, constraints, parts),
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

    // Measures the node through its modifier chain and measure policy and
    // stores the measurement in its parts, which hold all that a measure
    // writes. `None` when the measure of a child invalidated the node.
    #[inline]
    fn run_layout_node_measure(
        self: &Rc<Self>,
        applier: ApplierGuard<'_, MemoryApplier>,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        chain: ModifierChainInputs,
        constraints: Constraints,
        mut pools: Option<super::VecPools<'_>>,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let _child_errors = if let Some(pools) = pools.as_ref() {
            let child_errors = self.child_error.enter();
            let mut dropped_parent_data = DeferredParentDataDrop::default();
            self.bind_layout_children(
                &applier,
                (node_id, parts),
                &pools.child_ids,
                super::ChildPass::Measure,
                &mut dropped_parent_data,
            );
            drop(applier);
            dropped_parent_data.finish();
            Some(child_errors)
        } else {
            drop(applier);
            None
        };

        let has_children = pools.is_some();
        let mut empty_buffers = None;
        let (placements, placement_indices) = match pools.as_mut() {
            Some(pools) => (&mut pools.placements, &mut pools.placement_indices),
            None => {
                let (placements, indices) = empty_buffers.insert((Vec::new(), Vec::new()));
                (placements, indices)
            }
        };
        let runtime_state = parts.runtime_state().borrow();
        let start_revision = if has_children {
            parts.cache().revision()
        } else {
            0
        };
        let layout_state = parts.layout_state();
        let prev_geometry = (layout_state.size(), layout_state.content_offset());
        let measurement = self.measure_through_modifier_chain(
            (node_id, parts, &runtime_state),
            prev_geometry,
            chain,
            constraints,
            (placements, placement_indices),
        );
        if has_children {
            if let Some(err) = self.child_error.take() {
                self.abort_layout_measure(
                    (node_id, parts, &runtime_state),
                    prev_geometry,
                    measurement.inner_size,
                );
                return Err(err);
            }
            if parts.cache().revision() != start_revision {
                self.abort_layout_measure(
                    (node_id, parts, &runtime_state),
                    prev_geometry,
                    measurement.inner_size,
                );
                return Ok(None);
            }
        }
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        let moved_coordinators = runtime_state.take_moved_coordinators();
        if has_children {
            runtime_state.place_measured_children(
                (node_id, parts),
                &self.context,
                placements,
                placement_indices,
            );
        }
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
        let measured = measurement.measured_node();
        cache.store_held_measurement(
            constraints,
            measured,
            measurement.hold,
            measurement.ignores_child_sizes,
        );
        cache.clear_measure_and_layout_dirt();
        self.mark_invalidations(node_id, measurement.invalidations);
        measured
    }

    #[cold]
    #[inline(never)]
    fn abort_layout_measure(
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
        for child in runtime_state.child_states().iter() {
            child.record().set_measured_this_pass(false);
        }
        if runtime_state.take_moved_coordinators() {
            parts
                .layout_state()
                .note_geometry_change(node_id, &self.context);
        }
    }

    fn measure_through_modifier_chain(
        self: &Rc<Self>,
        (node_id, parts, runtime_state): (NodeId, &LayoutParts, &LayoutRuntimeState),
        prev_geometry: (Size, Point),
        chain: ModifierChainInputs,
        constraints: Constraints,
        (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
    ) -> ModifierChainMeasurement {
        let _reading = self.context.measure_reads.reading(node_id);
        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_states = runtime_state.child_states();
        let child_list = ChildMeasurableList::new(&child_states, self);
        let children = child_list.measurables(&chain);

        if !chain.uses_chain {
            let mut measurement = measure_without_modifier_chain(
                runtime_state,
                &scope,
                children,
                &child_states,
                constraints,
                chain,
                (placements, placement_indices),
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
            return measure_through_direct_chain(
                runtime_state,
                (children, &child_states),
                &scope,
                (chain, constraints),
                (placements, placement_indices),
            );
        }

        let mut measurement = measure_through_general_chain(
            (parts, runtime_state),
            (children, &child_states),
            &scope,
            (chain, constraints),
            prev_geometry,
            (&mut *placements, &mut *placement_indices),
        );
        // The window root node is a layout modifier that no direct chain
        // holds, so a window root measures here.
        if chain.window_root {
            place_popup_layer(
                (&child_list, &child_states),
                &measurement,
                placements,
                placement_indices,
            );
            measurement.seen_size = Size::default();
            measurement.own_size = OwnSize::InLayoutState;
            measurement.alignment_lines = cranpose_ui_layout::AlignmentLines::default();
        } else if let Some(centered) = self.center_node(
            node_id,
            measurement.size,
            constraints,
            chain.density.density(),
        ) {
            measurement.center(centered);
        }
        measurement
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
    (child_list, child_states): (&ChildMeasurableList<'_>, &[Rc<LayoutParts>]),
    measurement: &ModifierChainMeasurement,
    placements: &mut Vec<Placement>,
    placement_indices: &mut Vec<usize>,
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
    index_placements(child_states, placements, placement_indices);
}

fn measure_through_general_chain(
    (parts, runtime_state): (&LayoutParts, &LayoutRuntimeState),
    (children, child_states): (Measurables<'_>, &[Rc<LayoutParts>]),
    scope: &crate::density::DensityMeasureScope,
    (chain, constraints): (ModifierChainInputs, Constraints),
    prev_geometry: (Size, Point),
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
) -> ModifierChainMeasurement {
    let coordinators = &runtime_state.coordinator_chain;
    let policy = runtime_state.measure_policy();
    let trace = ChainMeasureTrace::default();
    let mut frame = CoordinatorFrame::new(
        policy,
        scope,
        children,
        child_states,
        placements,
        placement_indices,
    );
    frame.trace_to(&trace);
    let placeable = coordinators.measure(&frame, constraints);
    let (content_x, content_y) = placeable.content_offset();
    let invalidations = frame.take_invalidations();
    let size = Size {
        width: placeable.width(),
        height: placeable.height(),
    };
    let density = cranpose_ui_layout::MeasureScope::density(scope);
    ModifierChainMeasurement {
        size,
        seen_size: size,
        inner_size: trace.inner_size(),
        alignment_lines: placeable.alignment_lines(),
        content_offset: Point {
            x: content_x - chain.offset.x,
            y: content_y - chain.offset.y,
        },
        offset: chain.offset,
        own_size: OwnSize::AsSeen,
        hold: if chain.window_root {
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
                if held.hold.is_some() || !std::mem::take(&mut first) || !parts.cache().needs_hold()
                {
                    break held;
                }
            }
        },
        ignores_child_sizes: !chain.window_root
            && coordinators.ignores_child_sizes(policy, children, &trace),
        invalidations,
    }
}

fn measure_through_direct_chain(
    runtime_state: &LayoutRuntimeState,
    (children, child_states): (Measurables<'_>, &[Rc<LayoutParts>]),
    scope: &crate::density::DensityMeasureScope,
    (chain, constraints): (ModifierChainInputs, Constraints),
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
) -> ModifierChainMeasurement {
    let coordinators = &runtime_state.coordinator_chain;
    let policy = runtime_state.measure_policy();
    let density = cranpose_ui_layout::MeasureScope::density(scope);
    let entry = coordinators.enter_direct(constraints, density, HeldLinks::AllAndPolicy);
    let inner = policy.measure_into(scope, children, entry.inner, placements);
    let mut measure = DirectMeasure::of_policy(
        inner.size,
        inherited_alignment_lines(child_states, placements, placement_indices)
            .with_overrides(inner.alignment_lines),
        // Asked once: only the node of a text answers with no hold at first,
        // and a direct chain has none.
        if entry.asks_policy_hold() {
            policy.measure_hold(children, entry.inner, inner.size)
        } else {
            None
        },
    );
    if runtime_state.answered_sizes() == AnsweredSizes::MayBreakThem {
        measure.center_on(entry.inner, density);
    }
    coordinators.exit_direct(&entry, &mut measure);
    ModifierChainMeasurement {
        size: measure.size,
        seen_size: measure.size,
        inner_size: Some(inner.size),
        alignment_lines: measure.alignment_lines,
        content_offset: Point {
            x: measure.content_offset.x - chain.offset.x,
            y: measure.content_offset.y - chain.offset.y,
        },
        offset: chain.offset,
        own_size: OwnSize::AsSeen,
        hold: MeasuredHold {
            hold: measure.hold,
            alone: !entry.asks_policy_hold(),
        },
        ignores_child_sizes: policy.ignores_child_sizes(children, entry.inner),
        invalidations: 0,
    }
}

fn measure_without_modifier_chain(
    runtime_state: &LayoutRuntimeState,
    scope: &crate::density::DensityMeasureScope,
    children: Measurables<'_>,
    child_states: &[Rc<LayoutParts>],
    constraints: Constraints,
    chain: ModifierChainInputs,
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
) -> ModifierChainMeasurement {
    let policy = runtime_state.measure_policy();
    let measurement = policy.measure_into(scope, children, constraints, placements);
    ModifierChainMeasurement {
        size: measurement.size,
        seen_size: measurement.size,
        inner_size: None,
        alignment_lines: inherited_alignment_lines(child_states, placements, placement_indices)
            .with_overrides(measurement.alignment_lines),
        content_offset: Point::default(),
        offset: chain.offset,
        own_size: OwnSize::AsSeen,
        hold: MeasuredHold {
            hold: policy.measure_hold(children, constraints, measurement.size),
            alone: false,
        },
        ignores_child_sizes: policy.ignores_child_sizes(children, constraints),
        invalidations: 0,
    }
}
