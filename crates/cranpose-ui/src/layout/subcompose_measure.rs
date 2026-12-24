//! A subcompose node's policy result: from the slots of its last pass, or
//! from a pass that composes and measures the children it asks for.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{ApplierGuard, MemoryApplier, Node, NodeError, NodeId, TypedNodes};
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{AlignmentLines, Constraints, Placement};

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    coordinator_chain::{CoordinatorFrame, SubcomposeCoordinatorLeaf},
    core::Placeable,
    direct_chain::{DirectMeasure, HeldLinks},
    live_layout_node::{
        LiveLayoutNode, live_layout_node, live_layout_node_cold, live_layout_node_with_generation,
        live_subcompose_layout_node, live_subcompose_layout_node_with_generation,
    },
    placed_root_measurements::PlacedRootMeasurements,
};
use crate::{
    modifier::{Point, Size},
    render_state::AppContext,
    subcompose_layout::{
        MeasureCallbacks, MeasuredChildren, MeasuredSlots, SubcomposeLayoutNode,
        SubcomposeLayoutNodeHandle,
    },
    widgets::nodes::{ChildPlacement, LayoutNode, LayoutParts},
};

#[derive(Clone, Copy)]
pub(crate) enum SubcomposeChainPlan {
    Bypass {
        density: f32,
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

impl SubcomposeChainPlan {
    pub(super) fn density(&self) -> f32 {
        match *self {
            Self::Bypass { density, .. }
            | Self::Direct { density, .. }
            | Self::General { density, .. } => density,
        }
    }
}

pub(crate) struct SubcomposeMeasureStart {
    pub(crate) handle: SubcomposeLayoutNodeHandle,
    pub(crate) parts: Rc<LayoutParts>,
    pub(crate) plan: SubcomposeChainPlan,
    pub(crate) measured_children: Rc<MeasuredChildren>,
}

impl SubcomposeMeasureStart {
    pub(crate) fn new(
        handle: SubcomposeLayoutNodeHandle,
        parts: Rc<LayoutParts>,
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
pub(super) struct KeptSubcompose {
    pub(super) cached: MeasuredNode,
    pub(super) unplaced: KeptUnplaced,
    pub(super) start_revision: u32,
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
        parts: &LayoutParts,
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
                ..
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
            SubcomposeChainPlan::Direct { density, offset } => {
                let entry = parts
                    .runtime_state()
                    .borrow()
                    .coordinator_chain
                    .enter_direct(constraints, density, HeldLinks::Outer(0));
                let (result, composed) = self.subcompose_policy_result(
                    node_handle,
                    node_id,
                    entry.inner,
                    measured_children,
                    &measure_error,
                )?;
                if let Some(err) = measure_error.borrow_mut().take() {
                    return Err(err);
                }
                let mut measure =
                    DirectMeasure::of_policy(result.size, result.alignment_lines, None);
                measure.center_on(entry.inner, density);
                let (content_offset, moved_coordinators) = {
                    let runtime_state = parts.runtime_state().borrow();
                    runtime_state
                        .coordinator_chain
                        .exit_direct(&entry, &mut measure);
                    let content_offset = Point {
                        x: measure.content_offset.x - offset.x,
                        y: measure.content_offset.y - offset.y,
                    };
                    let state = parts.layout_state();
                    runtime_state.coordinator_chain.note_measured_geometry(
                        (state.size(), state.content_offset()),
                        (measure.size, content_offset),
                        Some(result.size),
                    );
                    (content_offset, runtime_state.take_moved_coordinators())
                };
                Ok(SubcomposeChainMeasurement {
                    size: measure.size,
                    offset,
                    content_offset,
                    explicit_lines: measure.alignment_lines,
                    inner_constraints: entry.inner,
                    placements: result.placements,
                    moved_coordinators,
                    invalidations: 0,
                    composed,
                })
            }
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

    #[inline(never)]
    fn measure_subcompose_general_chain(
        self: &Rc<Self>,
        (node_handle, parts, node_id): (&SubcomposeLayoutNodeHandle, &LayoutParts, NodeId),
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
            let runtime_state = parts.runtime_state().borrow();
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
        let moved_coordinators = {
            let runtime_state = parts.runtime_state().borrow();
            runtime_state.coordinator_chain.note_measured_geometry(
                (
                    parts.layout_state().size(),
                    parts.layout_state().content_offset(),
                ),
                (size, content_offset),
                inner_size,
            );
            runtime_state.take_moved_coordinators()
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
                            let size = measured.size;
                            Placeable::value(size.width, size.height, child_id)
                                .with_alignment_lines(measured.alignment_lines)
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
                    measured_children.borrow().last_measured(child_id)
                }),
                error: measure_error,
            },
        )?;
        Ok((result, true))
    }

    // Out of line like `keep_measurement`: few frames keep a subcompose node,
    // and keeping its child walk off `measure_node_untimed` keeps every layout
    // node visit small.
    #[inline(never)]
    pub(super) fn keep_subcompose_measurement(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        kept_subcompose: KeptSubcompose,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let KeptSubcompose {
            cached,
            unplaced,
            start_revision,
        } = kept_subcompose;
        if matches!(unplaced, KeptUnplaced::Present)
            && self.unplaced_subcompose_child_changed(node_id)
        {
            return Ok(None);
        }
        let Some(kept) = self.keep_subcompose_children(node_id, &cached)? else {
            return Ok(None);
        };
        let Ok(applier) = self.applier.try_borrow() else {
            return Ok(None);
        };
        let Some(node) = applier.typed_ref::<SubcomposeLayoutNode>(node_id) else {
            return Ok(None);
        };
        let cache = node.cache();
        if node.needs_measure()
            || Node::needs_layout(node)
            || cache.revision() != start_revision
            || !cache.has_measurement()
        {
            return Ok(None);
        }
        node.layout_parts().store_kept_measurement(constraints);
        node.clear_needs_layout();
        Ok(Some(kept))
    }

    #[inline]
    fn measure_subcompose_child(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        measured_children: &MeasuredChildren,
    ) -> Result<MeasuredNode, NodeError> {
        let before_generation = self
            .applier
            .try_borrow()
            .ok()
            .and_then(|applier| applier.live_node_generation(node_id));
        let measured = self.measure_node(node_id, constraints, CacheQuery::Ask)?;
        let mut recorded = false;
        if let Some(before_gen) = before_generation
            && let Ok(applier) = self.applier.try_borrow()
            && applier.live_node_generation(node_id) == Some(before_gen)
        {
            measured_children
                .borrow_mut()
                .record((node_id, before_gen), &measured);
            recorded = true;
        }
        if !recorded {
            measured_children.borrow_mut().clear_last_measured();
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
        let lines =
            self.place_listed_children(target, placements, placed_roots, composed_children)?;
        if let Some(measured) = composed_children
            && measured.borrow().has_entries()
        {
            self.unplace_left_out(measured);
        }
        Ok(lines)
    }

    // Unplaces the children that the policy measured and did not place: the
    // scene drops what it drew for them.
    #[inline(never)]
    fn unplace_left_out(&self, measured_children: &MeasuredChildren) {
        let Ok(applier) = self.applier.try_borrow() else {
            return;
        };
        for (child, measured_generation) in measured_children.borrow().unplaced_children() {
            if let Some((node, generation)) = live_layout_node_with_generation(&applier, child)
                && generation == measured_generation
            {
                node.parts().clear_placed(node.id(), &self.context);
            }
        }
    }

    fn place_listed_children(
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
        let Ok(applier) = self.applier.try_borrow() else {
            self.place_retained_carried_fallback(
                target,
                placements,
                carried,
                &mut alignment_lines,
            )?;
            return Ok(alignment_lines);
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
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
            if let Some(node) = layout_nodes.get(placement.node_id) {
                let live = LiveLayoutNode::Layout(node);
                live.place(retained, node_id, &self.context);
                live.keep_in_parent();
            } else if let Some(node) = live_subcompose_layout_node(&applier, placement.node_id) {
                node.place(retained, node_id, &self.context);
                node.keep_in_parent();
            }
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
                if let Some(applier) = applier.as_deref()
                    && let Some(node) = live_layout_node_cold(applier, placement.node_id)
                {
                    node.place(retained, target.0, &self.context);
                    node.keep_in_parent();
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
        target: (NodeId, Point, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        measured_children: &MeasuredChildren,
    ) -> Result<AlignmentLines, NodeError> {
        let (node_id, content_offset, _) = target;
        let mut alignment_lines = AlignmentLines::default();
        let mut carried = PlacedRootMeasurements::new(placed_roots);
        let mut index = 0;
        while index < placements.len() {
            if let Ok(applier) = self.applier.try_borrow() {
                let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
                let mut measured = measured_children.borrow_mut();
                while index < placements.len() {
                    let placement = &placements[index];
                    if let Some(child) = carried.next_measurement() {
                        let (policy_position, retained) =
                            subcompose_placement(content_offset, placement, child);
                        place_carried_live_child(
                            (&applier, &mut layout_nodes, &mut measured),
                            (node_id, placement.node_id),
                            retained,
                            &self.context,
                        );
                        merge_alignment_lines(&mut alignment_lines, child, policy_position);
                        index += 1;
                    } else if try_place_recorded_with_nodes(
                        (&applier, &mut layout_nodes, &mut measured),
                        (node_id, content_offset),
                        placement,
                        &self.context,
                        &mut alignment_lines,
                    ) {
                        index += 1;
                    } else {
                        break;
                    }
                }
                if index == placements.len() {
                    measured.finish();
                    return Ok(alignment_lines);
                }
            } else if let Some(child) = carried.next_measurement() {
                let (policy_position, _) =
                    subcompose_placement(content_offset, &placements[index], child);
                merge_alignment_lines(&mut alignment_lines, child, policy_position);
                index += 1;
                continue;
            }
            self.place_unmeasured_subcompose_child(
                target,
                &placements[index],
                &mut alignment_lines,
            )?;
            index += 1;
        }
        measured_children.borrow_mut().finish();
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
        let Ok(applier) = self.applier.try_borrow() else {
            return self.place_recorded_fallback(
                *target,
                placements,
                measured_children,
                alignment_lines,
            );
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        let mut measured = measured_children.borrow_mut();
        for (index, placement) in placements.iter().enumerate() {
            if !try_place_recorded_with_nodes(
                (&applier, &mut layout_nodes, &mut measured),
                (target.0, target.1),
                placement,
                &self.context,
                alignment_lines,
            ) {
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
        if let Some(slots) = measured.as_deref_mut()
            && let Some(applier) = applier.as_deref()
            && try_place_recorded_live_child(
                applier,
                slots,
                (target.0, target.1),
                placement,
                &self.context,
                alignment_lines,
            )
        {
            return Ok(());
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
        if let Ok(applier) = self.applier.try_borrow()
            && let Some(node) = live_layout_node(&applier, placement.node_id)
        {
            node.place(retained, node_id, &self.context);
            node.keep_in_parent();
        }
        merge_alignment_lines(alignment_lines, &recorded, policy_position);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn unplaced_subcompose_child_changed(&self, node_id: NodeId) -> bool {
        let Ok(applier) = self.applier.try_borrow() else {
            return true;
        };
        let Some(subcompose) = applier.typed_ref::<SubcomposeLayoutNode>(node_id) else {
            return true;
        };
        let Some(unplaced) = subcompose.unplaced_measured() else {
            return false;
        };
        let unplaced = unplaced.borrow();
        for (child_id, expected_generation) in unplaced.unplaced_children() {
            let dirty = live_layout_node_with_generation(&applier, child_id).is_none_or(
                |(node, generation)| generation != expected_generation || node.cache().dirt().any(),
            );
            if dirty {
                return true;
            }
        }
        false
    }
}

#[inline]
fn place_carried_live_child(
    (applier, layout_nodes, measured): (
        &MemoryApplier,
        &mut TypedNodes<'_, LayoutNode>,
        &mut MeasuredSlots,
    ),
    (placer, child_id): (NodeId, NodeId),
    retained: ChildPlacement,
    context: &AppContext,
) {
    if measured.has_unplaced() {
        let Some((node, generation)) = layout_nodes
            .node_with_generation(child_id)
            .map(|(node, generation)| (LiveLayoutNode::Layout(node), generation))
            .or_else(|| live_subcompose_layout_node_with_generation(applier, child_id))
        else {
            return;
        };
        node.place(retained, placer, context);
        node.keep_in_parent();
        measured.mark_placed((child_id, generation));
        return;
    }
    let Some(node) = layout_nodes
        .get(child_id)
        .map(LiveLayoutNode::Layout)
        .or_else(|| live_subcompose_layout_node(applier, child_id))
    else {
        return;
    };
    node.place(retained, placer, context);
    node.keep_in_parent();
}

#[inline]
fn try_place_recorded_with_nodes(
    (applier, layout_nodes, measured): (
        &MemoryApplier,
        &mut TypedNodes<'_, LayoutNode>,
        &mut MeasuredSlots,
    ),
    target: (NodeId, Point),
    placement: &Placement,
    context: &AppContext,
    alignment_lines: &mut AlignmentLines,
) -> bool {
    if let Some((node, generation)) = layout_nodes.node_with_generation(placement.node_id) {
        let Some(child) = measured.take_placed((placement.node_id, generation)) else {
            return false;
        };
        apply_live_placement(
            &LiveLayoutNode::Layout(node),
            target,
            placement,
            child,
            context,
            alignment_lines,
        );
        return true;
    }
    try_place_recorded_live_child(
        applier,
        measured,
        target,
        placement,
        context,
        alignment_lines,
    )
}

#[cold]
#[inline(never)]
fn try_place_recorded_live_child(
    applier: &MemoryApplier,
    measured: &mut MeasuredSlots,
    target: (NodeId, Point),
    placement: &Placement,
    context: &AppContext,
    alignment_lines: &mut AlignmentLines,
) -> bool {
    let Some((node, generation)) = live_layout_node_with_generation(applier, placement.node_id)
    else {
        return false;
    };
    let Some(child) = measured.take_placed((placement.node_id, generation)) else {
        return false;
    };
    apply_live_placement(&node, target, placement, child, context, alignment_lines);
    true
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
    target.merge(child.alignment_lines.translated(policy_position.y));
}
