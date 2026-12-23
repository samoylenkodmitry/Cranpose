//! The measure of a layout node through its modifier chain and measure
//! policy.

use std::rc::Rc;

use cranpose_core::{Applier, ApplierGuard, MemoryApplier, NodeError, NodeId};
use cranpose_ui_layout::{Constraints, MeasurableList, Measurables, Placement};

use super::{
    CacheQuery, LayoutBuilderState, LayoutNodeContext, LayoutNodeMeasure, LayoutNodeVisit,
    LayoutRuntimeState, MeasuredNode, ModifierChainInputs,
    apparent_size::{Centered, keeps},
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    inherited_alignment_lines,
    layout_child_measurable::ChildMeasurableList,
    layout_child_measure_state::{DeferredParentDataDrop, index_placements},
    live_layout_node::live_layout_node,
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::{LayoutNode, LayoutParts},
};

pub(super) struct ModifierChainMeasurement {
    pub(super) size: Size,
    pub(super) inner_size: Option<Size>,
    pub(super) alignment_lines: cranpose_ui_layout::AlignmentLines,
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

    #[cold]
    fn center(&mut self, centered: Centered) {
        self.offset.x += centered.offset.x;
        self.offset.y += centered.offset.y;
        self.alignment_lines = self.alignment_lines.translated(centered.offset.y);
        self.hold = None;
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
        LayoutNodeMeasure {
            parts,
            chain,
            pools,
        }: LayoutNodeMeasure<'_>,
    ) -> Result<MeasuredNode, NodeError> {
        let Some(measurement) =
            self.run_layout_node_measure(applier, (node_id, &parts), chain, constraints, pools)?
        else {
            return self.retry_invalidated_layout_node(node_id, constraints, parts);
        };
        let measured = measurement.measured_node();

        // The node's parts hold all its measure writes: no lookup of it.
        let layout_state = parts.layout_state();
        if measurement.moved_coordinators && layout_state.size() == measurement.size {
            layout_state.note_geometry_change(node_id, &self.context);
        }
        layout_state.set_size(Some(node_id), measurement.size, &self.context);
        layout_state.set_content_offset(Some(node_id), measurement.content_offset);
        let cache = parts.cache();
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
            return Ok(parts.held_measurement().unwrap_or_default());
        };
        drop(parts);
        let _guard = RetryInvalidatedGuard { prev };
        self.measure_node(node_id, constraints, CacheQuery::Reuse)
    }

    #[inline]
    fn run_layout_node_measure(
        self: &Rc<Self>,
        applier: ApplierGuard<'_, MemoryApplier>,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        chain: ModifierChainInputs,
        constraints: Constraints,
        mut pools: Option<super::VecPools<'_>>,
    ) -> Result<Option<ModifierChainMeasurement>, NodeError> {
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
        let (prev_geometry, mut measurement) = self.measure_chain_from_parts(
            (node_id, parts, &runtime_state),
            (chain, constraints),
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
        measurement.moved_coordinators = runtime_state.take_moved_coordinators();
        if has_children {
            runtime_state.place_measured_children(
                (node_id, parts),
                &self.context,
                placements,
                placement_indices,
            );
        }
        Ok(Some(measurement))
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

    fn measure_chain_from_parts(
        self: &Rc<Self>,
        (node_id, parts, runtime_state): (NodeId, &LayoutParts, &LayoutRuntimeState),
        (chain, constraints): (ModifierChainInputs, Constraints),
        buffers: (&mut Vec<Placement>, &mut Vec<usize>),
    ) -> ((Size, Point), ModifierChainMeasurement) {
        let state = parts.layout_state();
        let prev_geometry = (state.size(), state.content_offset());
        let mut measurement = self.measure_through_modifier_chain(
            node_id,
            runtime_state,
            prev_geometry,
            chain,
            constraints,
            buffers,
        );
        // A window root takes no place in its parent.
        if !chain.window_root
            && let Some(centered) = self.center_node(
                node_id,
                measurement.size,
                constraints,
                chain.density.density(),
            )
        {
            measurement.center(centered);
        }
        (prev_geometry, measurement)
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
        if keeps(size, constraints) {
            None
        } else {
            self.center_broken_node(node_id, size, constraints, density)
        }
    }

    #[cold]
    #[inline(never)]
    fn center_broken_node(
        &self,
        node_id: NodeId,
        size: Size,
        constraints: Constraints,
        density: f32,
    ) -> Option<Centered> {
        let mut centered = Centered::on_pixels(size, constraints, density)?;
        // Meshes stand in the frame of their node: a picture that is larger
        // than its place must not move them.
        let applier = self.applier.borrow();
        if live_layout_node(&applier, node_id).is_some_and(|node| node.draws_on_mesh()) {
            centered.offset = Point::default();
        }
        Some(centered)
    }

    pub(super) fn measure_through_modifier_chain(
        self: &Rc<Self>,
        node_id: NodeId,
        runtime_state: &LayoutRuntimeState,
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
            return measure_without_modifier_chain(
                runtime_state,
                &scope,
                children,
                &child_states,
                constraints,
                chain,
                (placements, placement_indices),
            );
        }

        let density = cranpose_ui_layout::MeasureScope::density(&scope);
        let mut trace = std::cell::RefCell::new(ChainMeasureTrace::default());
        let (size, accumulated, alignment_lines, invalidations) =
            if runtime_state.coordinator_chain.is_direct() {
                measure_through_direct_chain(
                    runtime_state,
                    children,
                    &child_states,
                    (&scope, density, constraints),
                    (placements, placement_indices),
                    trace.get_mut(),
                )
            } else {
                measure_through_general_chain(
                    runtime_state,
                    children,
                    &child_states,
                    &scope,
                    constraints,
                    (placements, placement_indices),
                    &trace,
                )
            };
        let trace = trace.get_mut();

        let measurement = ModifierChainMeasurement {
            alignment_lines,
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
                    density,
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
                (&child_list, &child_states),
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
    runtime_state: &LayoutRuntimeState,
    children: Measurables<'_>,
    child_states: &[Rc<LayoutParts>],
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
    child_states: &[Rc<LayoutParts>],
    (scope, density, constraints): (&crate::density::DensityMeasureScope, f32, Constraints),
    (placements, placement_indices): (&mut Vec<Placement>, &mut Vec<usize>),
    trace: &mut ChainMeasureTrace,
) -> (Size, Point, cranpose_ui_layout::AlignmentLines, u8) {
    let inner_constraints =
        runtime_state
            .coordinator_chain
            .enter_direct(constraints, density, trace);
    let measurement =
        runtime_state
            .measure_policy()
            .measure_into(scope, children, inner_constraints, placements);
    let inner_lines = inherited_alignment_lines(child_states, placements, placement_indices)
        .with_overrides(measurement.alignment_lines);
    let (size, accumulated, alignment_lines) = runtime_state.coordinator_chain.exit_direct(
        inner_constraints,
        measurement.size,
        inner_lines,
        trace,
    );
    (size, accumulated, alignment_lines, 0)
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
    let measurement =
        runtime_state
            .measure_policy()
            .measure_into(scope, children, constraints, placements);
    ModifierChainMeasurement {
        size: measurement.size,
        inner_size: None,
        alignment_lines: inherited_alignment_lines(child_states, placements, placement_indices)
            .with_overrides(measurement.alignment_lines),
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
