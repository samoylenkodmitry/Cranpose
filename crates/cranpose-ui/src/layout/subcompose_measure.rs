//! A subcompose node's policy result: from the slots of its last pass, or
//! from a pass that composes and measures the children it asks for.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{ApplierGuard, MemoryApplier, Node, NodeError, NodeId, TypedNodes};
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{AlignmentLines, Constraints, HeldIntrinsic, Placement};

use super::{
    CacheQuery, LayoutBuilderState, MeasuredNode,
    alignment_line_reads::lines_of_node,
    coordinator_chain::{ChainLeaf, CoordinatorFrame},
    core::Placeable,
    direct_chain::{DirectIntrinsicLeaf, DirectMeasure, HeldLinks},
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
    widgets::nodes::{ChildPlacement, IntrinsicKind, LayoutNode, LayoutParts},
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

impl ChainLeaf for SubcomposeLeaf<'_> {
    fn intrinsic_range(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        HeldIntrinsic::exact(0.0, kind.cross())
    }

    #[inline(never)]
    fn measure_leaf(&self, _: &CoordinatorFrame<'_>, constraints: Constraints) -> Size {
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
                self.builder.note_chain_policy(Vec::new(), lines);
                size
            }
            Err(err) => {
                let mut slot = self.measure_error.borrow_mut();
                if slot.is_none() {
                    *slot = Some(err);
                }
                Size::ZERO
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
        (node_handle, parts, node_id): (&SubcomposeLayoutNodeHandle, &LayoutParts, NodeId),
        (density, offset): (f32, Point),
        constraints: Constraints,
        measured_children: &MeasuredChildren,
        measure_error: &RefCell<Option<NodeError>>,
    ) -> Result<SubcomposeChainMeasurement, NodeError> {
        let entry = parts
            .runtime_state()
            .borrow()
            .coordinator_chain
            .enter_direct(
                constraints,
                density,
                HeldLinks::None,
                &DirectIntrinsicLeaf::Zero,
            );
        let (result, composed) = self.subcompose_policy_result(
            node_handle,
            node_id,
            entry.inner,
            measured_children,
            measure_error,
        )?;
        if let Some(err) = measure_error.borrow_mut().take() {
            return Err(err);
        }
        let mut hold = crate::widgets::nodes::MeasuredHold::None;
        let mut measure = DirectMeasure::of_policy(result.size, result.alignment_lines, &mut hold);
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
        let frame = CoordinatorFrame::for_leaf(self, density, &leaf);
        // The children of a subcompose layout give their baselines to none of
        // its own modifiers.
        let mut none = Vec::new();
        let (measured, explicit_lines) = self.with_open_chain(node_id, &mut none, || {
            let runtime_state = parts.runtime_state().borrow();
            runtime_state.coordinator_chain.measure(&frame, constraints)
        });
        let invalidations = frame.take_invalidations();
        if let Some(err) = measure_error.borrow_mut().take() {
            return Err(err);
        }

        let size = measured.size;
        let content_offset = Point {
            x: measured.content_offset.x - offset.x,
            y: measured.content_offset.y - offset.y,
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
            explicit_lines,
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
        let runtime_handle =
            self.applier
                .borrow()
                .runtime_handle()
                .ok_or(NodeError::MissingContext {
                    id: node_id,
                    reason: "runtime handle required for subcomposition",
                })?;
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
                                .with_alignment_lines_from(lines_of_node)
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
        target: (NodeId, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        composed_children: Option<&MeasuredChildren>,
    ) -> Result<(), NodeError> {
        self.place_listed_children(target, placements, placed_roots, composed_children)?;
        let Some(measured) = composed_children else {
            return Ok(());
        };
        let (left_out, placed_twice) = {
            let mut measured = measured.borrow_mut();
            (measured.has_entries(), measured.take_placed_twice())
        };
        if left_out {
            self.unplace_left_out(measured);
        }
        if placed_twice {
            self.keep_last_placements(target.0);
        }
        Ok(())
    }

    // Lists each child of `node_id` once, where the pass placed it last: a
    // node that the scene drew twice would leave it twice.
    #[cold]
    #[inline(never)]
    fn keep_last_placements(&self, node_id: NodeId) {
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| {
            log::warn!("a subcompose layout placed one child twice: it stays at the last place");
        });
        if let Ok(applier) = self.applier.try_borrow()
            && let Some(node) = applier.typed_ref::<SubcomposeLayoutNode>(node_id)
        {
            node.handle().keep_last_placements();
        }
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
        target: (NodeId, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        composed_children: Option<&MeasuredChildren>,
    ) -> Result<(), NodeError> {
        if placements.is_empty() {
            if let Some(measured_children) = composed_children {
                // No child was placed in this pass; every recorded slot stays unplaced.
                measured_children.borrow_mut().clear_last_measured();
            }
            return Ok(());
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
        self.place_recorded_subcompose_children(&target, placements, measured_children)
    }

    fn place_retained_carried_children(
        self: &Rc<Self>,
        target: (NodeId, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
    ) -> Result<(), NodeError> {
        let (node_id, _) = target;
        let mut carried = PlacedRootMeasurements::new(placed_roots);
        let Ok(applier) = self.applier.try_borrow() else {
            return self.place_retained_carried_fallback(target, placements, carried);
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        for (index, placement) in placements.iter().enumerate() {
            let Some(child) = carried.next_measurement() else {
                drop(applier);
                self.place_unmeasured_subcompose_child(target, placement)?;
                return self.place_retained_carried_fallback(
                    target,
                    &placements[index + 1..],
                    carried,
                );
            };
            let retained = subcompose_placement(placement, child);
            if let Some(node) = layout_nodes.get(placement.node_id) {
                let live = LiveLayoutNode::Layout(node);
                live.place(retained, node_id, &self.context);
                live.keep_in_parent();
            } else if let Some(node) = live_subcompose_layout_node(&applier, placement.node_id) {
                node.place(retained, node_id, &self.context);
                node.keep_in_parent();
            }
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn place_retained_carried_fallback(
        self: &Rc<Self>,
        target: (NodeId, Constraints),
        placements: &[Placement],
        mut carried: PlacedRootMeasurements<'_>,
    ) -> Result<(), NodeError> {
        let mut applier = self.applier.try_borrow().ok();
        for placement in placements {
            if let Some(child) = carried.next_measurement() {
                let retained = subcompose_placement(placement, child);
                if let Some(applier) = applier.as_deref()
                    && let Some(node) = live_layout_node_cold(applier, placement.node_id)
                {
                    node.place(retained, target.0, &self.context);
                    node.keep_in_parent();
                }
            } else {
                drop(applier.take());
                self.place_unmeasured_subcompose_child(target, placement)?;
                applier = self.applier.try_borrow().ok();
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn place_carried_subcompose_children(
        self: &Rc<Self>,
        target: (NodeId, Constraints),
        placements: &[Placement],
        placed_roots: &[Rc<LazyItemRoots>],
        measured_children: &MeasuredChildren,
    ) -> Result<(), NodeError> {
        let mut carried = PlacedRootMeasurements::new(placed_roots);
        let mut index = 0;
        while index < placements.len() {
            if let Ok(applier) = self.applier.try_borrow() {
                let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
                let mut measured = measured_children.borrow_mut();
                while index < placements.len() {
                    let placement = &placements[index];
                    if let Some(child) = carried.next_measurement() {
                        place_carried_live_child(
                            (&applier, &mut layout_nodes, &mut measured),
                            (target.0, placement.node_id),
                            subcompose_placement(placement, child),
                            &self.context,
                        );
                        index += 1;
                    } else if try_place_recorded_with_nodes(
                        (&applier, &mut layout_nodes, &mut measured),
                        target.0,
                        placement,
                        &self.context,
                    ) {
                        index += 1;
                    } else {
                        break;
                    }
                }
                if index == placements.len() {
                    measured.finish();
                    return Ok(());
                }
            } else if carried.next_measurement().is_some() {
                index += 1;
                continue;
            }
            self.place_unmeasured_subcompose_child(target, &placements[index])?;
            index += 1;
        }
        measured_children.borrow_mut().finish();
        Ok(())
    }

    #[inline]
    fn place_recorded_subcompose_children(
        self: &Rc<Self>,
        target: &(NodeId, Constraints),
        placements: &[Placement],
        measured_children: &MeasuredChildren,
    ) -> Result<(), NodeError> {
        let Ok(applier) = self.applier.try_borrow() else {
            return self.place_recorded_fallback(*target, placements, measured_children);
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        let mut measured = measured_children.borrow_mut();
        for (index, placement) in placements.iter().enumerate() {
            if !try_place_recorded_with_nodes(
                (&applier, &mut layout_nodes, &mut measured),
                target.0,
                placement,
                &self.context,
            ) {
                drop(measured);
                drop(applier);
                return self.place_recorded_fallback(
                    *target,
                    &placements[index..],
                    measured_children,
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
        target: (NodeId, Constraints),
        placements: &[Placement],
        measured_children: &MeasuredChildren,
    ) -> Result<(), NodeError> {
        let mut applier = self.applier.try_borrow().ok();
        let mut measured = Some(measured_children.borrow_mut());
        for placement in placements {
            self.place_recorded_or_measure(
                (&mut applier, &mut measured, measured_children),
                target,
                placement,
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
        target: (NodeId, Constraints),
        placement: &Placement,
    ) -> Result<(), NodeError> {
        if let Some(slots) = measured.as_deref_mut()
            && let Some(applier) = applier.as_deref()
            && try_place_recorded_live_child(applier, slots, target.0, placement, &self.context)
        {
            return Ok(());
        }
        drop(measured.take());
        drop(applier.take());
        self.place_unmeasured_subcompose_child(target, placement)?;
        *applier = self.applier.try_borrow().ok();
        *measured = Some(measured_children.borrow_mut());
        Ok(())
    }

    #[inline(never)]
    fn place_unmeasured_subcompose_child(
        self: &Rc<Self>,
        (node_id, inner_constraints): (NodeId, Constraints),
        placement: &Placement,
    ) -> Result<(), NodeError> {
        let recorded = self.measure_node(placement.node_id, inner_constraints, CacheQuery::Ask)?;
        let retained = subcompose_placement(placement, &recorded);
        if let Ok(applier) = self.applier.try_borrow()
            && let Some(node) = live_layout_node(&applier, placement.node_id)
        {
            node.place(retained, node_id, &self.context);
            node.keep_in_parent();
        }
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
    parent: NodeId,
    placement: &Placement,
    context: &AppContext,
) -> bool {
    if let Some((node, generation)) = layout_nodes.node_with_generation(placement.node_id) {
        let Some(child) = measured.take_placed((placement.node_id, generation)) else {
            return false;
        };
        apply_live_placement(
            &LiveLayoutNode::Layout(node),
            parent,
            placement,
            child,
            context,
        );
        return true;
    }
    try_place_recorded_live_child(applier, measured, parent, placement, context)
}

#[cold]
#[inline(never)]
fn try_place_recorded_live_child(
    applier: &MemoryApplier,
    measured: &mut MeasuredSlots,
    parent: NodeId,
    placement: &Placement,
    context: &AppContext,
) -> bool {
    let Some((node, generation)) = live_layout_node_with_generation(applier, placement.node_id)
    else {
        return false;
    };
    let Some(child) = measured.take_placed((placement.node_id, generation)) else {
        return false;
    };
    apply_live_placement(&node, parent, placement, child, context);
    true
}

#[inline]
fn apply_live_placement(
    node: &LiveLayoutNode<'_>,
    node_id: NodeId,
    placement: &Placement,
    child: &MeasuredNode,
    context: &AppContext,
) {
    let retained = subcompose_placement(placement, child);
    node.place(retained, node_id, context);
    node.keep_in_parent();
}

fn subcompose_placement(placement: &Placement, child: &MeasuredNode) -> ChildPlacement {
    let position = Point {
        x: placement.x + child.offset.x,
        y: placement.y + child.offset.y,
    };
    ChildPlacement::new(position, placement.z_index)
}

type MeasureSubcomposeFn =
    fn(&Rc<LayoutBuilderState>, NodeId, Constraints) -> Result<MeasuredNode, NodeError>;

static MEASURE_SUBCOMPOSE: std::sync::OnceLock<MeasureSubcomposeFn> = std::sync::OnceLock::new();

pub(crate) fn register() {
    MEASURE_SUBCOMPOSE.get_or_init(|| LayoutBuilderState::measure_subcompose_node);
}

#[inline]
pub(super) fn measure_if_registered(
    state: &Rc<LayoutBuilderState>,
    node_id: NodeId,
    constraints: Constraints,
) -> Result<MeasuredNode, NodeError> {
    match MEASURE_SUBCOMPOSE.get() {
        Some(measure) => measure(state, node_id, constraints),
        None => Ok(MeasuredNode::default()),
    }
}
