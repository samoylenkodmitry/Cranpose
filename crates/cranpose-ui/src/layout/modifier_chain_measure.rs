//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::{ops::Deref, rc::Rc};

use cranpose_core::{Applier, ApplierGuard, MemoryApplier, NodeError, NodeId};
use cranpose_ui_layout::{Constraints, MeasurableList, Measurables, Placement};

use super::{
    CacheQuery, KeptNode, LayoutBuilderState, LayoutNodeContext, LayoutRuntimeState, MeasuredNode,
    ModifierChainInputs, VecPools,
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    inherited_alignment_lines,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{
        ChildList, clear_measured_this_pass, index_placements, place_measured_children,
        place_measured_children_with_lines,
    },
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{LayoutNode, PartsIndex, PartsRef},
};

enum MeasureParts<'a> {
    Borrowed(&'a PartsRef),
    Owned(PartsRef),
}

impl Deref for MeasureParts<'_> {
    type Target = PartsRef;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(parts) => parts,
            Self::Owned(parts) => parts,
        }
    }
}

enum LayoutNodeVisit<'a> {
    Cached(MeasuredNode),
    Keep(KeptNode),
    Measure(LayoutNodeMeasure<'a>),
}

struct LayoutNodeMeasure<'a> {
    parts: MeasureParts<'a>,
    chain: ModifierChainInputs,
}

pub(super) struct ModifierChainMeasurement {
    pub(super) size: Size,
    pub(super) inner_size: Option<Size>,
    pub(super) alignment_lines: cranpose_ui_layout::AlignmentLines,
    pub(super) deferred_lines_y: Option<f32>,
    pub(super) content_offset: Point,
    pub(super) offset: Point,
    pub(super) window_root: bool,
    pub(super) hold: Option<cranpose_ui_layout::ConstraintsHold>,
    pub(super) ignores_child_sizes: bool,
    pub(super) invalidations: u8,
    pub(super) moved_coordinators: bool,
}

impl ModifierChainMeasurement {
    #[inline]
    pub(super) fn measured_node(&self) -> MeasuredNode {
        MeasuredNode::new(self.size, self.offset, self.content_offset)
            .with_alignment_lines(self.alignment_lines)
            .with_window_root(self.window_root)
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the chain measure in its file"
)]
impl LayoutBuilderState {
    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(super) fn measure_layout_node(
        self: &Rc<Self>,
        node_id: NodeId,
        known_parts: Option<&PartsRef>,
        constraints: Constraints,
        mut query: CacheQuery,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        loop {
            let Ok(mut applier) = self.applier.try_borrow() else {
                return Ok(None);
            };
            let mut pools = None;
            match applier.with_node::<LayoutNode, _>(node_id, |node| {
                self.visit_layout_node(node, known_parts, constraints, query, &mut pools)
            }) {
                Ok(LayoutNodeVisit::Measure(measure)) => {
                    return self
                        .measure_changed_layout_node(applier, node_id, constraints, measure, pools)
                        .map(Some);
                }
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
        }
    }

    #[inline]
    fn visit_layout_node<'a, 'p>(
        &'a self,
        node: &mut LayoutNode,
        known_parts: Option<&'p PartsRef>,
        constraints: Constraints,
        query: CacheQuery,
        pools_slot: &mut Option<VecPools<'a>>,
    ) -> LayoutNodeVisit<'p> {
        let parts = if let Some(known) = known_parts
            && node.parts_handle() == known.handle()
        {
            match self.check_layout_cache(
                node,
                known.parts(),
                known.child_span(),
                constraints,
                query,
                || known.clone(),
            ) {
                Some(visit) => return visit,
                None => MeasureParts::Borrowed(known),
            }
        } else {
            match node.with_live_slot(|slot| {
                match self.check_layout_cache(
                    node,
                    slot.parts(),
                    slot.children(),
                    constraints,
                    query,
                    || slot.pin(),
                ) {
                    Some(visit) => Ok(visit),
                    None => Err(MeasureParts::Owned(slot.pin())),
                }
            }) {
                Ok(visit) => return visit,
                Err(parts) => parts,
            }
        };

        let chain = parts
            .parts()
            .runtime_state()
            .borrow_mut()
            .bind_node(parts.index(), node);
        if !node.children.is_empty() || parts.child_span().is_some() {
            let mut pools = VecPools::acquire(&self.frame_arena);
            node.children.extend_packed_into(&mut pools.child_ids);
            *pools_slot = Some(pools);
        }
        LayoutNodeVisit::Measure(LayoutNodeMeasure { parts, chain })
    }

    #[inline]
    fn check_layout_cache<'p>(
        &self,
        node: &LayoutNode,
        parts: &crate::widgets::nodes::LayoutParts,
        children: Option<crate::widgets::nodes::ChildSpan>,
        constraints: Constraints,
        query: CacheQuery,
        pin: impl FnOnce() -> PartsRef,
    ) -> Option<LayoutNodeVisit<'p>> {
        parts.clear_placed(node.node_id(), &self.context);
        if parts.cache().is_plain_empty() {
            parts.cache().set_epoch(self.cache_epoch);
            return None;
        }
        if let Some(measured) =
            query.measurement_to_keep(node, parts, constraints, self.cache_floor)
        {
            if children.is_none() {
                parts.store_kept_measurement(constraints);
                parts.cache().clear_layout_dirt();
                return Some(LayoutNodeVisit::Cached(measured));
            }
            return Some(LayoutNodeVisit::Keep(KeptNode {
                measured,
                parts: pin(),
                ignores_child_sizes: parts.cache().ignores_child_sizes(),
            }));
        }
        parts.activate_cache(self.cache_epoch);
        if query.reuses()
            && !parts.cache().dirt().any()
            && let Some(cached) = parts.reuse_measurement(constraints)
        {
            parts.cache().clear_needs_measure();
            parts.cache().clear_layout_dirt();
            return Some(LayoutNodeVisit::Cached(cached));
        }
        parts.cache().clear_measurement();
        None
    }

    // Measures a layout node that `visit_layout_node` found changed, through
    // its modifier chain and measure policy, and stores the measurement in
    // the node's parts. Out of line: a kept or cached node, which most visits
    // find, returns without the stack room and registers of the measure.
    #[inline(never)]
    fn measure_changed_layout_node(
        self: &Rc<Self>,
        applier: ApplierGuard<'_, MemoryApplier>,
        node_id: NodeId,
        constraints: Constraints,
        LayoutNodeMeasure { parts, chain }: LayoutNodeMeasure<'_>,
        pools: Option<VecPools<'_>>,
    ) -> Result<MeasuredNode, NodeError> {
        let start_revision = parts.parts().cache().revision();
        let (invalidated, measurement) = self.run_layout_node_measure(
            applier,
            (node_id, &parts, start_revision),
            chain,
            constraints,
            pools,
        )?;
        let measured = measurement.measured_node();
        if !parts.is_live() {
            return Ok(measured);
        }
        if invalidated {
            return self.retry_invalidated_layout_measure(node_id, constraints, measured);
        }

        // The node's parts hold all its measure writes: no lookup of it.
        let key = parts.index();
        let slot_parts = parts.parts();
        let layout_state = slot_parts.layout_state();
        if measurement.moved_coordinators && layout_state.size() == measurement.size {
            layout_state.note_geometry_change(node_id, &self.context);
        }
        layout_state.set_size(Some(node_id), measurement.size, &self.context);
        layout_state.set_content_offset(key, Some(node_id), measurement.content_offset);
        let cache = slot_parts.cache();
        cache.store_held_measurement(
            constraints,
            measured,
            measurement.hold,
            measurement.ignores_child_sizes,
        );
        cache.clear_measure_and_layout_dirt();
        self.mark_invalidations(node_id, measurement.invalidations);
        Ok(measured)
    }

    // Re-runs a layout measure once out of line when a child callback mutated
    // this node's children or cache during the first attempt.
    #[cold]
    #[inline(never)]
    fn retry_invalidated_layout_measure(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        fallback: MeasuredNode,
    ) -> Result<MeasuredNode, NodeError> {
        struct RetryReset<'a> {
            slot: &'a std::cell::Cell<Option<NodeId>>,
            prev: Option<NodeId>,
        }
        impl Drop for RetryReset<'_> {
            fn drop(&mut self) {
                self.slot.set(self.prev);
            }
        }
        if self.retrying_node.get() == Some(node_id) {
            return Ok(fallback);
        }
        let _guard = RetryReset {
            slot: &self.retrying_node,
            prev: self.retrying_node.replace(Some(node_id)),
        };
        Ok(self
            .measure_layout_node(node_id, None, constraints, CacheQuery::Reuse)?
            .unwrap_or(fallback))
    }

    fn run_layout_node_measure(
        self: &Rc<Self>,
        mut applier: ApplierGuard<'_, MemoryApplier>,
        (node_id, parts, start_revision): (NodeId, &PartsRef, u32),
        chain: ModifierChainInputs,
        constraints: Constraints,
        mut pools: Option<VecPools<'_>>,
    ) -> Result<(bool, ModifierChainMeasurement), NodeError> {
        let (mut empty_placements, mut empty_indices) = (Vec::new(), Vec::new());
        let has_children = pools.is_some();
        let (_child_errors, child_list, placements, placement_indices) = match pools.as_mut() {
            Some(pools) => {
                let child_errors = self.child_error.enter();
                let child_list = self.bind_layout_children(
                    &mut applier,
                    parts,
                    &pools.child_ids,
                    &mut pools.bound_children,
                    super::ChildPass::Measure,
                )?;
                (
                    Some(child_errors),
                    child_list,
                    &mut pools.placements,
                    &mut pools.placement_indices,
                )
            }
            None => (
                None,
                ChildList::empty(parts.handle()),
                &mut empty_placements,
                &mut empty_indices,
            ),
        };
        drop(applier);

        let key = parts.index();
        let slot_parts = parts.parts();
        let runtime_state = slot_parts.runtime_state().borrow();
        let (prev_geometry, mut measurement) = self.measure_chain_from_parts(
            (node_id, parts, &runtime_state, child_list),
            (chain, constraints),
            (placements, placement_indices),
        );
        if has_children && let Some(err) = self.child_error.take() {
            if parts.is_live() {
                runtime_state.coordinator_chain.note_measured_geometry(
                    key,
                    prev_geometry,
                    prev_geometry,
                    measurement.inner_size,
                );
                if runtime_state.take_moved_coordinators() {
                    slot_parts
                        .layout_state()
                        .note_geometry_change(node_id, &self.context);
                }
            }
            clear_measured_this_pass(child_list);
            return Err(err);
        }
        if !parts.is_live() {
            finish_retired_layout_measure(
                child_list,
                placements,
                placement_indices,
                &mut measurement,
            );
            return Ok((false, measurement));
        }
        if slot_parts.cache().revision() != start_revision {
            if has_children {
                clear_measured_this_pass(child_list);
            }
            return Ok((true, measurement));
        }
        runtime_state.coordinator_chain.note_measured_geometry(
            key,
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        measurement.moved_coordinators = runtime_state.take_moved_coordinators();
        self.finish_layout_node_placements(
            node_id,
            child_list,
            (placements, placement_indices),
            &mut measurement,
        );
        Ok((false, measurement))
    }

    #[inline]
    fn finish_layout_node_placements(
        &self,
        node_id: NodeId,
        child_list: ChildList<'_>,
        (placements, placement_indices): (&[Placement], &mut Vec<usize>),
        measurement: &mut ModifierChainMeasurement,
    ) {
        if !child_list.is_empty() {
            if let Some(translate_y) = measurement.deferred_lines_y {
                let inherited = place_measured_children_with_lines(
                    node_id,
                    child_list,
                    &self.context,
                    placements,
                    placement_indices,
                );
                let combined = inherited.with_overrides(measurement.alignment_lines);
                measurement.alignment_lines = if translate_y != 0.0 {
                    combined.translated(translate_y)
                } else {
                    combined
                };
            } else {
                place_measured_children(
                    node_id,
                    child_list,
                    &self.context,
                    placements,
                    placement_indices,
                );
            }
        } else if let Some(translate_y) = measurement.deferred_lines_y
            && translate_y != 0.0
        {
            measurement.alignment_lines = measurement.alignment_lines.translated(translate_y);
        }
    }

    fn measure_chain_from_parts(
        self: &Rc<Self>,
        (node_id, parts, runtime_state, child_list): (
            NodeId,
            &PartsRef,
            &LayoutRuntimeState,
            ChildList<'_>,
        ),
        (chain, constraints): (ModifierChainInputs, Constraints),
        buffers: (&mut Vec<Placement>, &mut Vec<usize>),
    ) -> ((Size, Point), ModifierChainMeasurement) {
        let key = parts.index();
        let state = parts.parts().layout_state();
        let prev_geometry = (state.size(), state.content_offset(key));
        let measurement = self.measure_through_modifier_chain(
            (node_id, key),
            runtime_state,
            child_list,
            prev_geometry,
            (chain, constraints),
            buffers,
        );
        (prev_geometry, measurement)
    }

    pub(super) fn measure_through_modifier_chain(
        self: &Rc<Self>,
        (node_id, key): (NodeId, PartsIndex),
        runtime_state: &LayoutRuntimeState,
        child_states: ChildList<'_>,
        prev_geometry: (Size, Point),
        (chain, constraints): (ModifierChainInputs, Constraints),
        (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
    ) -> ModifierChainMeasurement {
        let _reading = self.context.measure_reads.reading(node_id);
        let scope = crate::density::DensityMeasureScope::new(chain.density);
        let child_list = ChildMeasurableList::new(child_states, self);
        let children = child_list.measurables(&chain);

        if !chain.uses_chain {
            return measure_without_modifier_chain(
                runtime_state,
                &scope,
                children,
                child_states,
                constraints,
                chain,
                (placements, placement_indices),
            );
        }

        let density = cranpose_ui_layout::MeasureScope::density(&scope);
        let mut trace = std::cell::RefCell::new(ChainMeasureTrace::default());
        let (size, accumulated, alignment_lines, deferred_lines_y, invalidations) =
            if runtime_state.coordinator_chain.is_direct() {
                measure_through_direct_chain(
                    runtime_state,
                    children,
                    child_states,
                    (&scope, density, constraints, chain.window_root),
                    (placements, placement_indices),
                    trace.get_mut(),
                )
            } else {
                let (size, accumulated, alignment_lines, invalidations) =
                    measure_through_general_chain(
                        runtime_state,
                        children,
                        child_states,
                        &scope,
                        constraints,
                        (placements, placement_indices),
                        &trace,
                    );
                (size, accumulated, alignment_lines, None, invalidations)
            };
        let trace = trace.get_mut();

        let measurement = ModifierChainMeasurement {
            alignment_lines,
            deferred_lines_y,
            size,
            inner_size: trace.inner_size,
            content_offset: Point {
                x: accumulated.x - chain.offset.x,
                y: accumulated.y - chain.offset.y,
            },
            offset: chain.offset,
            window_root: chain.window_root,
            hold: if chain.window_root {
                None
            } else {
                runtime_state.coordinator_chain.measured_hold(
                    (key, density),
                    runtime_state.measure_policy(),
                    children,
                    trace,
                    size,
                    prev_geometry,
                )
            },
            ignores_child_sizes: !chain.window_root
                && runtime_state.coordinator_chain.ignores_child_sizes(
                    runtime_state.measure_policy(),
                    children,
                    trace,
                ),
            invalidations,
            moved_coordinators: false,
        };
        // A window root measures through its chain: the window root node is
        // a layout modifier.
        if chain.window_root {
            place_popup_layer(
                (&child_list, child_states),
                &measurement,
                placements,
                placement_indices,
            );
        }
        measurement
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

#[cold]
#[inline(never)]
fn finish_retired_layout_measure(
    child_list: ChildList<'_>,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
    measurement: &mut ModifierChainMeasurement,
) {
    if !child_list.is_empty() {
        if let Some(translate_y) = measurement.deferred_lines_y {
            let inherited = inherited_alignment_lines(child_list, placements, placement_indices);
            measurement.alignment_lines = inherited
                .with_overrides(measurement.alignment_lines)
                .translated(translate_y);
        }
        clear_measured_this_pass(child_list);
    } else if let Some(translate_y) = measurement.deferred_lines_y {
        measurement.alignment_lines = measurement.alignment_lines.translated(translate_y);
    }
}

// Measures a window root's popup layer at the window root's own size and
// places it over the whole node: the measure policy laid out the other
// children only.
#[cold]
#[inline(never)]
fn place_popup_layer(
    (child_list, child_states): (&ChildMeasurableList<'_>, ChildList<'_>),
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
    runtime_state: &LayoutRuntimeState,
    children: Measurables<'_>,
    child_states: ChildList<'_>,
    scope: &crate::density::DensityMeasureScope,
    constraints: Constraints,
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
    trace: &std::cell::RefCell<ChainMeasureTrace>,
) -> (Size, Point, cranpose_ui_layout::AlignmentLines, u8) {
    let frame = CoordinatorFrame::new(
        runtime_state.measure_policy(),
        scope,
        children,
        child_states,
        placements,
        placement_indices,
    )
    .with_trace(trace);
    let placeable = runtime_state.coordinator_chain.measure(&frame, constraints);
    let (content_x, content_y) = placeable.content_offset();
    let invalidations = frame.take_invalidations();

    (
        Size {
            width: placeable.width(),
            height: placeable.height(),
        },
        Point {
            x: content_x,
            y: content_y,
        },
        placeable.alignment_lines(),
        invalidations,
    )
}

fn measure_through_direct_chain(
    runtime_state: &LayoutRuntimeState,
    children: Measurables<'_>,
    child_states: ChildList<'_>,
    (scope, density, constraints, window_root): (
        &crate::density::DensityMeasureScope,
        f32,
        Constraints,
        bool,
    ),
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
    trace: &mut ChainMeasureTrace,
) -> (
    Size,
    Point,
    cranpose_ui_layout::AlignmentLines,
    Option<f32>,
    u8,
) {
    let inner_constraints =
        runtime_state
            .coordinator_chain
            .enter_direct(constraints, density, trace);
    let measurement =
        runtime_state
            .measure_policy()
            .measure_into(scope, children, inner_constraints, placements);
    if !window_root
        && runtime_state
            .coordinator_chain
            .has_at_most_one_direct_y_offset()
    {
        let (size, accumulated, _) = runtime_state.coordinator_chain.exit_direct(
            inner_constraints,
            measurement.size,
            cranpose_ui_layout::AlignmentLines::default(),
            trace,
        );
        return (
            size,
            accumulated,
            measurement.alignment_lines,
            Some(accumulated.y),
            0,
        );
    }
    let inner_lines = inherited_alignment_lines(child_states, placements, placement_indices)
        .with_overrides(measurement.alignment_lines);
    let (size, accumulated, alignment_lines) = runtime_state.coordinator_chain.exit_direct(
        inner_constraints,
        measurement.size,
        inner_lines,
        trace,
    );
    (size, accumulated, alignment_lines, None, 0)
}

fn measure_without_modifier_chain(
    runtime_state: &LayoutRuntimeState,
    scope: &crate::density::DensityMeasureScope,
    children: Measurables<'_>,
    child_states: ChildList<'_>,
    constraints: Constraints,
    chain: ModifierChainInputs,
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
) -> ModifierChainMeasurement {
    let measurement =
        runtime_state
            .measure_policy()
            .measure_into(scope, children, constraints, placements);
    let (alignment_lines, deferred_lines_y) = if chain.window_root {
        (
            inherited_alignment_lines(child_states, placements, placement_indices)
                .with_overrides(measurement.alignment_lines),
            None,
        )
    } else {
        (measurement.alignment_lines, Some(0.0))
    };
    ModifierChainMeasurement {
        size: measurement.size,
        inner_size: None,
        alignment_lines,
        deferred_lines_y,
        content_offset: Point::default(),
        offset: chain.offset,
        window_root: chain.window_root,
        hold: if chain.window_root {
            None
        } else {
            runtime_state
                .measure_policy()
                .measure_hold(children, constraints, measurement.size)
        },
        ignores_child_sizes: !chain.window_root
            && runtime_state
                .measure_policy()
                .ignores_child_sizes(children, constraints),
        invalidations: 0,
        moved_coordinators: false,
    }
}
