//! The measure of a layout node through its modifier chain and measure
//! policy.

use cranpose_core::{Applier, NodeId};
use cranpose_ui_layout::{Constraints, Measurable, Measurables, Placement};

use super::{
    LayoutBuilderState, LayoutNodeContext, LayoutRuntimeState, ModifierChainInputs,
    coordinator_chain::{ChainMeasureTrace, CoordinatorFrame},
    inherited_alignment_lines,
    layout_child_measurable::LayoutChildMeasurable,
    layout_child_measure_state::index_placements,
    layout_runtime_state::{ChildMeasurableList, popup_layer_in},
};
use crate::{
    modifier::{Point, Size},
    widgets::nodes::LayoutNode,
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
    pub(super) fn measured_node(&self) -> super::MeasuredNode {
        super::MeasuredNode::new(self.size, self.offset, self.content_offset)
            .with_alignment_lines(self.alignment_lines)
            .with_window_root(self.window_root)
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the chain measure in its file"
)]
impl LayoutBuilderState {
    pub(super) fn run_layout_node_measure(
        self: &std::rc::Rc<Self>,
        mut applier: cranpose_core::ApplierGuard<'_, cranpose_core::MemoryApplier>,
        (node_id, parts): (NodeId, &std::rc::Rc<crate::widgets::nodes::LayoutParts>),
        chain: ModifierChainInputs,
        constraints: Constraints,
        pools: Option<super::VecPools<'_>>,
    ) -> Result<ModifierChainMeasurement, cranpose_core::NodeError> {
        let Some(mut pools) = pools else {
            drop(applier);
            let runtime_state = parts.runtime_state().borrow();
            let (mut empty_placements, mut empty_indices) = (Vec::new(), Vec::new());
            let (prev_geometry, mut measurement) = self.measure_chain_from_parts(
                (node_id, parts, &runtime_state),
                (chain, constraints),
                (&mut empty_placements, &mut empty_indices),
            );
            runtime_state.coordinator_chain.note_measured_geometry(
                prev_geometry,
                (measurement.size, measurement.content_offset),
                measurement.inner_size,
            );
            measurement.moved_coordinators = runtime_state.take_moved_coordinators();
            return Ok(measurement);
        };
        let _frame_binding_cleanup = self.child_error.enter(parts.runtime_state());
        self.bind_layout_children(
            &mut applier,
            (node_id, parts),
            &pools.child_ids,
            super::ChildPass::Measure,
        )?;
        drop(applier);

        let runtime_state = parts.runtime_state().borrow();
        let (prev_geometry, mut measurement) = self.measure_chain_from_parts(
            (node_id, parts, &runtime_state),
            (chain, constraints),
            (&mut pools.placements, &mut pools.placement_indices),
        );
        if let Some(err) = self.child_error.take() {
            runtime_state.coordinator_chain.note_measured_geometry(
                prev_geometry,
                prev_geometry,
                measurement.inner_size,
            );
            for child in runtime_state.child_states().iter() {
                child.record().set_measured_this_pass(false);
            }
            if runtime_state.take_moved_coordinators() {
                parts
                    .layout_state()
                    .note_geometry_change(node_id, &self.context);
            }
            return Err(err);
        }
        runtime_state.coordinator_chain.note_measured_geometry(
            prev_geometry,
            (measurement.size, measurement.content_offset),
            measurement.inner_size,
        );
        measurement.moved_coordinators = runtime_state.take_moved_coordinators();
        runtime_state.place_measured_children(
            (node_id, parts),
            &self.context,
            &pools.placements,
            &pools.placement_indices,
        );
        Ok(measurement)
    }

    fn measure_chain_from_parts(
        &self,
        (node_id, parts, runtime_state): (
            NodeId,
            &crate::widgets::nodes::LayoutParts,
            &LayoutRuntimeState,
        ),
        (chain, constraints): (ModifierChainInputs, Constraints),
        buffers: (&mut Vec<Placement>, &mut Vec<usize>),
    ) -> ((Size, Point), ModifierChainMeasurement) {
        let state = parts.layout_state();
        let prev_geometry = (state.size(), state.content_offset());
        let measurement = self.measure_through_modifier_chain(
            node_id,
            runtime_state,
            prev_geometry,
            chain,
            constraints,
            buffers,
        );
        (prev_geometry, measurement)
    }

    pub(super) fn measure_through_modifier_chain(
        &self,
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
        let child_list = ChildMeasurableList::new(&child_states);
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
            place_popup_layer(&child_states, &measurement, placements, placement_indices);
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
    child_states: &[LayoutChildMeasurable],
    measurement: &ModifierChainMeasurement,
    placements: &mut Vec<Placement>,
    placement_indices: &mut Vec<usize>,
) {
    let Some(layer) = popup_layer_in(child_states) else {
        return;
    };
    let child_id = layer.record().child_id();
    // Through the trait object, as a measure policy measures a child: a
    // direct call gives the child measure a caller that changes its inlining
    // on every node's path (+0.07% instructions on a shrinking layout).
    let layer: &dyn Measurable = layer;
    let _placeable = layer.measure(Constraints::tight(
        measurement.size.width,
        measurement.size.height,
    ));
    placements.push(Placement::new(
        child_id,
        -measurement.content_offset.x,
        -measurement.content_offset.y,
        0.0,
    ));
    index_placements(child_states, placements, placement_indices);
}

fn measure_through_general_chain(
    runtime_state: &LayoutRuntimeState,
    children: Measurables<'_>,
    child_states: &[LayoutChildMeasurable],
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
    child_states: &[LayoutChildMeasurable],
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
    child_states: &[LayoutChildMeasurable],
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
