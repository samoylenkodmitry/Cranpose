//! A subcompose node's policy result: from the slots of its last pass, or
//! from a pass that composes and measures the children it asks for.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{Applier, ApplierGuard, MemoryApplier, NodeError, NodeId};
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{AlignmentLines, Constraints, Placement};

use super::{
    CacheQuery, KeptChildren, LayoutBuilderState, MeasuredNode,
    coordinator_chain::{CoordinatorFrame, SubcomposeCoordinatorLeaf},
    core::Placeable,
    keep_measurement::ChildSizePolicy,
    live_layout_node::{LiveLayoutNode, read_live_layout_node},
    placed_children::PlacedChildren,
    placed_root_measurements::PlacedRootMeasurements,
};
use crate::{
    modifier::{Point, Size},
    render_state::AppContext,
    subcompose_layout::{
        MeasureCallbacks, MeasuredChildren, MeasuredSlots, SubcomposeLayoutNode,
        SubcomposeLayoutNodeHandle,
    },
    widgets::nodes::{ChildPlacement, LayoutParts, LayoutReadGuard, PartsIndex, PartsRef},
};

#[derive(Clone, Copy)]
pub(crate) enum SubcomposeChainPlan {
    Bypass {
        offset: Point,
        moved_coordinators: bool,
    },
    Direct {
        density: f32,
        offset: Point,
    },
    General {
        density: f32,
        offset: Point,
    },
}

pub(crate) struct SubcomposeMeasureStart {
    pub(crate) handle: SubcomposeLayoutNodeHandle,
    pub(crate) parts: PartsRef,
    pub(crate) plan: SubcomposeChainPlan,
    pub(crate) measured_children: Rc<MeasuredChildren>,
}

impl SubcomposeMeasureStart {
    pub(crate) fn new(
        handle: SubcomposeLayoutNodeHandle,
        parts: PartsRef,
        plan: SubcomposeChainPlan,
        measured_children: Rc<MeasuredChildren>,
    ) -> Self {
        Self {
            handle,
            parts,
            plan,
            measured_children,
        }
    }
}

pub(super) struct SubcomposeChainMeasurement {
    pub(super) size: Size,
    pub(super) offset: Point,
    pub(super) content_offset: Point,
    pub(super) explicit_lines: AlignmentLines,
    pub(super) inner_constraints: Constraints,
    pub(super) placements: Vec<Placement>,
    pub(super) moved_coordinators: bool,
    pub(super) invalidations: u8,
    pub(super) composed: bool,
}

struct SubcomposeLeaf<'a> {
    builder: &'a Rc<LayoutBuilderState>,
    node_handle: &'a SubcomposeLayoutNodeHandle,
    node_id: NodeId,
    measured_children: &'a MeasuredChildren,
    measure_error: &'a RefCell<Option<NodeError>>,
    measured_policy: RefCell<Option<(Constraints, cranpose_ui_layout::MeasureResult)>>,
    composed: std::cell::Cell<bool>,
}

impl SubcomposeCoordinatorLeaf for SubcomposeLeaf<'_> {
    #[inline(never)]
    fn measure_leaf(&self, constraints: Constraints) -> Placeable {
        match self.builder.subcompose_policy_result(
            self.node_handle,
            self.node_id,
            constraints,
            self.measured_children,
            self.measure_error,
        ) {
            Ok((result, composed)) => {
                if composed {
                    self.composed.set(true);
                }
                let size = result.size;
                let lines = result.alignment_lines;
                *self.measured_policy.borrow_mut() = Some((constraints, result));
                Placeable::value(size.width, size.height, NodeId::default())
                    .with_alignment_lines(lines)
            }
            Err(err) => {
                let mut slot = self.measure_error.borrow_mut();
                if slot.is_none() {
                    *slot = Some(err);
                }
                Placeable::value(0.0, 0.0, NodeId::default())
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum KeptUnplaced {
    Empty,
    Present,
}

impl KeptUnplaced {
    #[inline]
    pub(super) fn of(subcompose: &SubcomposeLayoutNode) -> Self {
        if subcompose.unplaced_measured().is_some() {
            Self::Present
        } else {
            Self::Empty
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the subcompose policy result in its file"
)]
impl LayoutBuilderState {
    pub(super) fn measure_subcompose_through_modifier_chain(
        self: &Rc<Self>,
        node_handle: &SubcomposeLayoutNodeHandle,
        parts: &PartsRef,
        node_id: NodeId,
        plan: SubcomposeChainPlan,
        constraints: Constraints,
        measured_children: &MeasuredChildren,
    ) -> Result<SubcomposeChainMeasurement, NodeError> {
        let measure_error = RefCell::new(None);
        match plan {
            SubcomposeChainPlan::Bypass {
                offset,
                moved_coordinators,
            } => {
                let (result, composed) = self.subcompose_policy_result(
                    node_handle,
                    node_id,
                    constraints,
                    measured_children,
                    &measure_error,
                )?;
                if let Some(err) = measure_error.borrow_mut().take() {
                    return Err(err);
                }
                Ok(SubcomposeChainMeasurement {
                    size: result.size,
                    offset,
                    content_offset: Point::default(),
                    explicit_lines: result.alignment_lines,
                    inner_constraints: constraints,
                    placements: result.placements,
                    moved_coordinators,
                    invalidations: 0,
                    composed,
                })
            }
            SubcomposeChainPlan::Direct { density, offset } => self
                .measure_subcompose_direct_chain(
                    (node_handle, parts, node_id),
                    (density, offset),
                    constraints,
                    measured_children,
                    &measure_error,
                ),
            SubcomposeChainPlan::General { density, offset } => self
                .measure_subcompose_general_chain(
                    (node_handle, parts, node_id),
                    (density, offset),
                    constraints,
                    measured_children,
                    &measure_error,
                ),
        }
    }

    fn measure_subcompose_direct_chain(
        self: &Rc<Self>,
        (node_handle, parts, node_id): (&SubcomposeLayoutNodeHandle, &PartsRef, NodeId),
        (density, offset): (f32, Point),
        constraints: Constraints,
        measured_children: &MeasuredChildren,
        measure_error: &RefCell<Option<NodeError>>,
    ) -> Result<SubcomposeChainMeasurement, NodeError> {
        let mut trace = super::coordinator_chain::ChainMeasureTrace::default();
        let inner_constraints = parts
            .parts()
            .runtime_state()
            .borrow()
            .coordinator_chain
            .enter_direct(constraints, density, &mut trace);
        let (result, composed) = self.subcompose_policy_result(
            node_handle,
            node_id,
            inner_constraints,
            measured_children,
            measure_error,
        )?;
        if let Some(err) = measure_error.borrow_mut().take() {
            return Err(err);
        }
        if !parts.is_live() {
            return Ok(SubcomposeChainMeasurement {
                size: result.size,
                offset,
                content_offset: Point::default(),
                explicit_lines: result.alignment_lines,
                inner_constraints,
                placements: result.placements,
                moved_coordinators: false,
                invalidations: 0,
                composed,
            });
        }
        let key = parts.index();
        let slot_parts = parts.parts();
        let (size, content_offset, explicit_lines, moved_coordinators) = {
            let runtime_state = slot_parts.runtime_state().borrow();
            let (size, accumulated, explicit_lines) = runtime_state.coordinator_chain.exit_direct(
                inner_constraints,
                result.size,
                result.alignment_lines,
                &mut trace,
            );
            let content_offset = Point {
                x: accumulated.x - offset.x,
                y: accumulated.y - offset.y,
            };
            let state = slot_parts.layout_state();
            runtime_state.coordinator_chain.note_measured_geometry(
                key,
                (state.size(), state.content_offset(key)),
                (size, content_offset),
                Some(result.size),
            );
            let moved = runtime_state.take_moved_coordinators();
            (size, content_offset, explicit_lines, moved)
        };
        Ok(SubcomposeChainMeasurement {
            size,
            offset,
            content_offset,
            explicit_lines,
            inner_constraints,
            placements: result.placements,
            moved_coordinators,
            invalidations: 0,
            composed,
        })
    }

    #[inline(never)]
    fn measure_subcompose_general_chain(
        self: &Rc<Self>,
        (node_handle, parts, node_id): (&SubcomposeLayoutNodeHandle, &PartsRef, NodeId),
        (density, offset): (f32, Point),
        constraints: Constraints,
        measured_children: &MeasuredChildren,
        measure_error: &RefCell<Option<NodeError>>,
    ) -> Result<SubcomposeChainMeasurement, NodeError> {
        let leaf = SubcomposeLeaf {
            builder: self,
            node_handle,
            node_id,
            measured_children,
            measure_error,
            measured_policy: RefCell::new(None),
            composed: std::cell::Cell::new(false),
        };
        let frame = CoordinatorFrame::for_subcompose(density, &leaf);
        let placeable = {
            let runtime_state = parts.parts().runtime_state().borrow();
            runtime_state.coordinator_chain.measure(&frame, constraints)
        };
        let invalidations = frame.take_invalidations();
        if let Some(err) = measure_error.borrow_mut().take() {
            return Err(err);
        }

        let (content_x, content_y) = placeable.content_offset();
        let size = Size {
            width: placeable.width(),
            height: placeable.height(),
        };
        let content_offset = Point {
            x: content_x - offset.x,
            y: content_y - offset.y,
        };
        let measured_policy = leaf.measured_policy.into_inner();
        let inner_size = measured_policy.as_ref().map(|(_, result)| result.size);
        let moved_coordinators = if parts.is_live() {
            let key = parts.index();
            let slot_parts = parts.parts();
            let runtime_state = slot_parts.runtime_state().borrow();
            runtime_state.coordinator_chain.note_measured_geometry(
                key,
                (
                    slot_parts.layout_state().size(),
                    slot_parts.layout_state().content_offset(key),
                ),
                (size, content_offset),
                inner_size,
            );
            runtime_state.take_moved_coordinators()
        } else {
            false
        };
        let (inner_constraints, placements) = measured_policy
            .map_or((constraints, Vec::new()), |(inner, result)| {
                (inner, result.placements)
            });
        Ok(SubcomposeChainMeasurement {
            size,
            offset,
            content_offset,
            explicit_lines: placeable.alignment_lines(),
            inner_constraints,
            placements,
            moved_coordinators,
            invalidations,
            composed: leaf.composed.get(),
        })
    }

    // The result of `node_handle`'s policy at `constraints`: from the slots
    // of its last pass where its retained measure policy keeps them, else
    // from a pass that composes, which puts the children it measures in
    // `measured_children` and its first failure in `measure_error`.
    pub(super) fn subcompose_policy_result(
        self: &Rc<Self>,
        node_handle: &SubcomposeLayoutNodeHandle,
        node_id: NodeId,
        constraints: Constraints,
        measured_children: &MeasuredChildren,
        measure_error: &RefCell<Option<NodeError>>,
    ) -> Result<(cranpose_ui_layout::MeasureResult, bool), NodeError> {
        let _reading = self.context.measure_reads.reading(node_id);
        if let Some(result) = node_handle.measure_retained(&self.applier, node_id, constraints) {
            return Ok((result, false));
        }
        let runtime_handle = {
            let mut runtime_handle = self.runtime_handle.borrow_mut();
            if runtime_handle.is_none()
                && let Ok(applier) = self.applier.try_borrow()
            {
                *runtime_handle = applier.runtime_handle();
            }
            runtime_handle.clone().ok_or(NodeError::MissingContext {
                id: node_id,
                reason: "runtime handle required for subcomposition",
            })?
        };
        let result = node_handle.measure_with_callbacks(
            &self.applier,
            &runtime_handle,
            node_id,
            constraints,
            MeasureCallbacks {
                measurer: Box::new(|child_id: NodeId, child_constraints: Constraints| {
                    match self.measure_subcompose_child(
                        child_id,
                        child_constraints,
                        measured_children,
                    ) {
                        Ok(measured) => {
                            let size = measured.size_for_parent();
                            Placeable::value(size.width, size.height, child_id)
                                .with_alignment_lines(measured.alignment_lines_for_parent())
                        }
                        Err(err) => {
                            measured_children.borrow_mut().clear_last_measured();
                            let mut slot = measure_error.borrow_mut();
                            if slot.is_none() {
                                *slot = Some(err);
                            }
                            Placeable::value(0.0, 0.0, child_id)
                        }
                    }
                }),
                retained_measure_lookup: Box::new(|child_id| {
                    let node_generation = self
                        .applier
                        .try_borrow()
                        .ok()
                        .map(|applier| applier.node_generation(child_id))?;
                    measured_children
                        .borrow()
                        .last_measured(child_id, node_generation)
                }),
                error: measure_error,
            },
        )?;
        Ok((result, true))
    }

    pub(super) fn keep_subcompose_measurement(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        cached: &MeasuredNode,
        unplaced: KeptUnplaced,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let _read_guard = LayoutReadGuard::enter();
        let Some((parts, start_revision)) = self.with_applier_result(|applier| {
            match applier.with_node::<SubcomposeLayoutNode, _>(node_id, |node| {
                let parts = node.parts_ref();
                let rev = parts.parts().cache().revision();
                (parts, rev)
            }) {
                Ok(pair) => Ok(Some(pair)),
                Err(NodeError::Missing { .. } | NodeError::TypeMismatch { .. }) => Ok(None),
                Err(err) => Err(err),
            }
        })?
        else {
            return Ok(None);
        };
        if matches!(unplaced, KeptUnplaced::Present)
            && self.unplaced_subcompose_child_changed(node_id)?
        {
            return Ok(None);
        }
        let kept = self.remeasure_changed_children(
            node_id,
            &PlacedChildren::Subcompose(node_id),
            cached,
            ChildSizePolicy::Sensitive,
            |child_id| self.subcompose_child_change(child_id),
            |child_id| self.mark_measured_without_policy(child_id),
        )?;
        let Some(KeptChildren { measured: kept, .. }) = kept else {
            return Ok(None);
        };
        if !parts.is_live() {
            return Ok(None);
        }
        let slot_parts = parts.parts();
        if slot_parts.cache().revision() != start_revision || !slot_parts.cache().has_measurement()
        {
            return Ok(None);
        }
        slot_parts.store_kept_measurement(constraints);
        slot_parts.cache().clear_layout_dirt();
        Ok(Some(kept))
    }

    #[inline]
    fn measure_subcompose_child(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        measured_children: &MeasuredChildren,
    ) -> Result<MeasuredNode, NodeError> {
        let generation_before = self
            .applier
            .try_borrow()
            .ok()
            .map(|applier| applier.node_generation(node_id));
        let measured = self.measure_node(node_id, constraints, CacheQuery::Ask)?;
        if let Ok(mut applier) = self.applier.try_borrow() {
            let node_generation = applier.node_generation(node_id);
            if generation_before == Some(node_generation) {
                let _recorded = read_live_layout_node(&mut applier, node_id, |node| {
                    node.with_parts(|parts, key| {
                        record_subcompose_child_slot(
                            measured_children,
                            parts,
                            key,
                            node_id,
                            node_generation,
                            &measured,
                        );
                    });
                });
            }
        }
        Ok(measured)
    }

    pub(super) fn place_subcompose_children(
        self: &Rc<Self>,
        target: (NodeId, Point, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        composed_children: Option<&MeasuredChildren>,
    ) -> Result<AlignmentLines, NodeError> {
        if placements.is_empty() {
            if let Some(measured_children) = composed_children {
                // No child was placed in this pass; every recorded slot stays unplaced.
                measured_children.borrow_mut().clear_last_measured();
            }
            return Ok(AlignmentLines::default());
        }
        let measured_children = match composed_children {
            Some(measured) if placed_roots.is_empty() || measured.borrow().has_entries() => {
                measured
            }
            _ => return self.place_retained_carried_children(target, placements, placed_roots),
        };
        if !placed_roots.is_empty() {
            return self.place_carried_subcompose_children(
                target,
                placements,
                placed_roots,
                measured_children,
            );
        }
        let mut alignment_lines = AlignmentLines::default();
        self.place_recorded_subcompose_children(
            &target,
            placements,
            measured_children,
            &mut alignment_lines,
        )?;
        Ok(alignment_lines)
    }

    fn place_retained_carried_children(
        self: &Rc<Self>,
        target: (NodeId, Point, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
    ) -> Result<AlignmentLines, NodeError> {
        let (node_id, content_offset, _) = target;
        let mut alignment_lines = AlignmentLines::default();
        let mut carried = PlacedRootMeasurements::new(placed_roots);
        let Ok(mut applier) = self.applier.try_borrow() else {
            self.place_retained_carried_fallback(
                target,
                placements,
                carried,
                &mut alignment_lines,
            )?;
            return Ok(alignment_lines);
        };
        for (index, placement) in placements.iter().enumerate() {
            let Some(child) = carried.next_measurement() else {
                drop(applier);
                self.place_unmeasured_subcompose_child(target, placement, &mut alignment_lines)?;
                self.place_retained_carried_fallback(
                    target,
                    &placements[index + 1..],
                    carried,
                    &mut alignment_lines,
                )?;
                return Ok(alignment_lines);
            };
            let (policy_position, retained) =
                subcompose_placement(content_offset, placement, child);
            let _placed = read_live_layout_node(&mut applier, placement.node_id, |node| {
                node.place(retained, node_id, &self.context);
                node.keep_in_parent();
            });
            merge_alignment_lines(&mut alignment_lines, child, policy_position);
        }
        Ok(alignment_lines)
    }

    #[cold]
    #[inline(never)]
    fn place_retained_carried_fallback(
        self: &Rc<Self>,
        target: (NodeId, Point, Constraints),
        placements: &[Placement],
        mut carried: PlacedRootMeasurements<'_>,
        alignment_lines: &mut AlignmentLines,
    ) -> Result<(), NodeError> {
        let mut applier = self.applier.try_borrow().ok();
        for placement in placements {
            if let Some(child) = carried.next_measurement() {
                let (policy_position, retained) = subcompose_placement(target.1, placement, child);
                if let Some(applier) = applier.as_mut() {
                    let _placed = read_live_layout_node(applier, placement.node_id, |node| {
                        node.place(retained, target.0, &self.context);
                        node.keep_in_parent();
                    });
                }
                merge_alignment_lines(alignment_lines, child, policy_position);
            } else {
                drop(applier.take());
                self.place_unmeasured_subcompose_child(target, placement, alignment_lines)?;
                applier = self.applier.try_borrow().ok();
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn place_carried_subcompose_children(
        self: &Rc<Self>,
        (node_id, content_offset, inner_constraints): (NodeId, Point, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        measured_children: &MeasuredChildren,
    ) -> Result<AlignmentLines, NodeError> {
        let mut alignment_lines = AlignmentLines::default();
        let mut applier = self.applier.try_borrow().ok();
        let mut carried = PlacedRootMeasurements::new(placed_roots);
        let mut measured = Some(measured_children.borrow_mut());
        for placement in placements {
            if let Some(child) = carried.next_measurement() {
                let (policy_position, retained) =
                    subcompose_placement(content_offset, placement, child);
                if let Some(applier) = applier.as_mut() {
                    let node_generation = applier.node_generation(placement.node_id);
                    let _placed = read_live_layout_node(applier, placement.node_id, |node| {
                        node.place(retained, node_id, &self.context);
                        node.keep_in_parent();
                        if let Some(slots) = measured.as_deref_mut()
                            && slots.has_unplaced()
                            && let Some(slot) = node.subcompose_slot()
                        {
                            slots.mark_placed(slot, placement.node_id, node_generation);
                        }
                    });
                }
                merge_alignment_lines(&mut alignment_lines, child, policy_position);
                continue;
            }
            self.place_recorded_or_measure(
                (&mut applier, &mut measured, measured_children),
                (node_id, content_offset, inner_constraints),
                placement,
                &mut alignment_lines,
            )?;
        }
        if let Some(mut measured) = measured {
            measured.finish();
        }
        Ok(alignment_lines)
    }

    #[inline]
    fn place_recorded_subcompose_children(
        self: &Rc<Self>,
        target: &(NodeId, Point, Constraints),
        placements: &[Placement],
        measured_children: &MeasuredChildren,
        alignment_lines: &mut AlignmentLines,
    ) -> Result<(), NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return self.place_recorded_fallback(
                *target,
                placements,
                measured_children,
                alignment_lines,
            );
        };
        let mut measured = measured_children.borrow_mut();
        for (index, placement) in placements.iter().enumerate() {
            let node_generation = applier.node_generation(placement.node_id);
            let placed = read_live_layout_node(&mut applier, placement.node_id, |node| {
                let Some(child) = measured.take_placed(
                    node.subcompose_slot(),
                    placement.node_id,
                    node_generation,
                ) else {
                    return false;
                };
                apply_live_placement(
                    &node,
                    (target.0, target.1),
                    placement,
                    child,
                    &self.context,
                    alignment_lines,
                );
                true
            })
            .ok()
            .flatten()
            .unwrap_or(false);
            if !placed {
                drop(measured);
                drop(applier);
                return self.place_recorded_fallback(
                    *target,
                    &placements[index..],
                    measured_children,
                    alignment_lines,
                );
            }
        }
        measured.finish();
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn place_recorded_fallback(
        self: &Rc<Self>,
        target: (NodeId, Point, Constraints),
        placements: &[Placement],
        measured_children: &MeasuredChildren,
        alignment_lines: &mut AlignmentLines,
    ) -> Result<(), NodeError> {
        let mut applier = self.applier.try_borrow().ok();
        let mut measured = Some(measured_children.borrow_mut());
        for placement in placements {
            self.place_recorded_or_measure(
                (&mut applier, &mut measured, measured_children),
                target,
                placement,
                alignment_lines,
            )?;
        }
        if let Some(mut measured) = measured {
            measured.finish();
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn place_recorded_or_measure<'a, 'b>(
        self: &'b Rc<Self>,
        (applier, measured, measured_children): (
            &mut Option<ApplierGuard<'b, MemoryApplier>>,
            &mut Option<std::cell::RefMut<'a, MeasuredSlots>>,
            &'a MeasuredChildren,
        ),
        target: (NodeId, Point, Constraints),
        placement: &Placement,
        alignment_lines: &mut AlignmentLines,
    ) -> Result<(), NodeError> {
        if let Some(slots) = measured.as_deref_mut() {
            let lookup = applier.as_deref_mut().map(|applier| {
                let node_generation = applier.node_generation(placement.node_id);
                let slot = read_live_layout_node(applier, placement.node_id, |node| {
                    node.subcompose_slot()
                })
                .ok()
                .flatten()
                .flatten();
                (slot, node_generation)
            });
            if let Some((slot, node_generation)) = lookup
                && let Some(child) = slots.take_placed(slot, placement.node_id, node_generation)
            {
                let (policy_position, retained) = subcompose_placement(target.1, placement, child);
                if let Some(applier) = applier.as_deref_mut() {
                    let _placed = read_live_layout_node(applier, placement.node_id, |node| {
                        node.place(retained, target.0, &self.context);
                        node.keep_in_parent();
                    });
                }
                merge_alignment_lines(alignment_lines, child, policy_position);
                return Ok(());
            }
        }
        drop(measured.take());
        drop(applier.take());
        self.place_unmeasured_subcompose_child(target, placement, alignment_lines)?;
        *applier = self.applier.try_borrow().ok();
        *measured = Some(measured_children.borrow_mut());
        Ok(())
    }

    #[inline(never)]
    fn place_unmeasured_subcompose_child(
        self: &Rc<Self>,
        (node_id, content_offset, inner_constraints): (NodeId, Point, Constraints),
        placement: &Placement,
        alignment_lines: &mut AlignmentLines,
    ) -> Result<(), NodeError> {
        let recorded = self.measure_node(placement.node_id, inner_constraints, CacheQuery::Ask)?;
        let (policy_position, retained) =
            subcompose_placement(content_offset, placement, &recorded);
        if let Ok(mut applier) = self.applier.try_borrow() {
            let _placed = read_live_layout_node(&mut applier, placement.node_id, |node| {
                node.place(retained, node_id, &self.context);
                node.keep_in_parent();
            });
        }
        merge_alignment_lines(alignment_lines, &recorded, policy_position);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn unplaced_subcompose_child_changed(&self, node_id: NodeId) -> Result<bool, NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return Ok(true);
        };
        let Ok(unplaced) =
            applier.with_node::<SubcomposeLayoutNode, _>(node_id, |node| node.unplaced_measured())
        else {
            return Ok(true);
        };
        let Some(unplaced) = unplaced else {
            return Ok(false);
        };
        let unplaced = unplaced.borrow();
        for child_id in unplaced.unplaced_ids() {
            let dirty = read_live_layout_node(&mut applier, child_id, |node| {
                node.with_parts(|parts, _| parts.cache().dirt().any())
            })?
            .unwrap_or(true);
            if dirty {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[inline]
fn apply_live_placement(
    node: &LiveLayoutNode<'_>,
    (node_id, content_offset): (NodeId, Point),
    placement: &Placement,
    child: &MeasuredNode,
    context: &AppContext,
    alignment_lines: &mut AlignmentLines,
) {
    let (policy_position, retained) = subcompose_placement(content_offset, placement, child);
    node.place(retained, node_id, context);
    node.keep_in_parent();
    merge_alignment_lines(alignment_lines, child, policy_position);
}

#[inline]
fn record_subcompose_child_slot(
    measured_children: &MeasuredChildren,
    parts: &LayoutParts,
    key: PartsIndex,
    child_id: NodeId,
    node_generation: u32,
    measured: &MeasuredNode,
) {
    let record = parts.record();
    let current = record.subcompose_slot(key);
    let assigned =
        measured_children
            .borrow_mut()
            .record(current, child_id, node_generation, measured);
    if assigned != current {
        record.set_subcompose_slot(key, assigned);
    }
}

fn subcompose_placement(
    content_offset: Point,
    placement: &Placement,
    child: &MeasuredNode,
) -> (Point, ChildPlacement) {
    let policy_position = Point {
        x: content_offset.x + placement.x,
        y: content_offset.y + placement.y,
    };
    let retained_position = Point {
        x: placement.x + child.offset.x,
        y: placement.y + child.offset.y,
    };
    (
        policy_position,
        ChildPlacement::new(retained_position, placement.z_index),
    )
}

fn merge_alignment_lines(
    target: &mut AlignmentLines,
    child: &MeasuredNode,
    policy_position: Point,
) {
    target.merge(
        child
            .alignment_lines_for_parent()
            .translated(policy_position.y),
    );
}
