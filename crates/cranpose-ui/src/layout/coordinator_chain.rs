// A layout node's chain of coordinators: its layout modifiers, each
// measuring the next and the last its measure policy, with the sizes and
// offsets each measure leaves on them.
use std::cell::{Cell, RefCell};

use cranpose_core::NodeId;
use cranpose_ui_layout::{AlignmentLines, Constraints, HeldIntrinsic, Measurables, MeasurePolicy};
use smallvec::SmallVec;

#[path = "coordinator_chain_sync.rs"]
mod sync;

use super::{
    LayoutBuilderState, LayoutNodeContext, ModifierChainInputs,
    alignment_line_reads::lines_of_chain_content,
    apparent_size::Centered,
    chain_state::{
        CHAIN_ALL_DIRECT_BIT, CHAIN_HAS_OFFSET_BIT, CHAIN_MOVED_BIT, CHAIN_PLACED_BIT,
        CHAIN_USES_CHAIN_BIT, CHAIN_WINDOW_ROOT_BIT, ChainState, same_size_bits,
    },
    coordinator_node::{CoordinatorNodes, LinkNodes, LinkSource},
    core::{Measurable, Placeable},
    direct_chain::{
        DirectEntry, DirectIntrinsicLeaf, DirectMeasure, HeldLinks, ResolvedIntrinsicLeaf,
    },
};
use crate::{
    modifier::{Point, Rect as GeometryRect, Size},
    widgets::nodes::{IntrinsicKind, MeasuredHold},
};

pub(super) trait SubcomposeCoordinatorLeaf {
    fn measure_leaf(&self, constraints: Constraints) -> Size;
}

enum CoordinatorLeaf<'a> {
    Policy {
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
    },
    Subcompose(&'a dyn SubcomposeCoordinatorLeaf),
}

enum ChainLines<'a> {
    Open(&'a LayoutBuilderState),
    Local(Cell<AlignmentLines>),
}

// What one measure of a chain gave its coordinators and its measure policy,
// for the hold of the measure. Kept on the stack for the duration of that
// measure.
#[derive(Default)]
pub(super) struct ChainMeasureTrace {
    // Of the coordinators inside the outermost one, whose constraints are
    // the node's own.
    inside: RefCell<SmallVec<[Constraints; 2]>>,
    // The constraints of the measure policy and the size it answered.
    policy: Cell<Option<(Constraints, Size)>>,
}

impl ChainMeasureTrace {
    fn note(&self, index: usize, constraints: Constraints) {
        let Some(index) = index.checked_sub(1) else {
            return;
        };
        let mut inside = self.inside.borrow_mut();
        if inside.len() <= index {
            inside.resize(index + 1, Constraints::tight(0.0, 0.0));
        }
        inside[index] = constraints;
    }

    // The constraints of the coordinator `index` inside the outermost one.
    fn inside(&self, index: usize) -> Constraints {
        let inside = self.inside.borrow();
        inside
            .get(index)
            .copied()
            .unwrap_or_else(|| Constraints::tight(0.0, 0.0))
    }

    pub(super) fn inner_size(&self) -> Option<Size> {
        self.policy.get().map(|(_, size)| size)
    }
}

pub(super) struct CoordinatorFrame<'a> {
    lines: ChainLines<'a>,
    density: f32,
    invalidations: Cell<u8>,
    trace: Option<&'a ChainMeasureTrace>,
    leaf: CoordinatorLeaf<'a>,
}

impl<'a> CoordinatorFrame<'a> {
    fn with_lines(
        lines: ChainLines<'a>,
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
    ) -> Self {
        Self {
            lines,
            density: scope.density(),
            invalidations: Cell::new(0),
            trace: None,
            leaf: CoordinatorLeaf::Policy {
                measure_policy,
                scope,
                measurables,
            },
        }
    }

    pub(super) fn new(
        pass: &'a LayoutBuilderState,
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
    ) -> Self {
        Self::with_lines(ChainLines::Open(pass), measure_policy, scope, measurables)
    }

    pub(super) fn new_local(
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
    ) -> Self {
        Self::with_lines(
            ChainLines::Local(Cell::new(AlignmentLines::default())),
            measure_policy,
            scope,
            measurables,
        )
    }

    pub(super) fn trace_to(&mut self, trace: &'a ChainMeasureTrace) {
        self.trace = Some(trace);
    }

    pub(super) fn for_subcompose(
        pass: &'a LayoutBuilderState,
        density: f32,
        leaf: &'a dyn SubcomposeCoordinatorLeaf,
    ) -> Self {
        Self {
            lines: ChainLines::Open(pass),
            density,
            invalidations: Cell::new(0),
            trace: None,
            leaf: CoordinatorLeaf::Subcompose(leaf),
        }
    }

    #[inline]
    fn note_link(&self, own: AlignmentLines, offset: f32) {
        match &self.lines {
            ChainLines::Local(lines) => {
                let current = lines.get();
                lines.set(if (offset.to_bits() << 1) == 0 {
                    current.with_overrides(own)
                } else {
                    current.translated(offset).with_overrides(own)
                });
            }
            ChainLines::Open(pass) => pass.note_chain_link(own, offset),
        }
    }

    #[cold]
    #[inline(never)]
    fn note_centered_offset(&self, offset: f32) {
        self.note_link(AlignmentLines::default(), offset);
    }

    #[inline]
    pub(super) fn take_local_lines(&self) -> AlignmentLines {
        match &self.lines {
            ChainLines::Local(lines) => lines.get(),
            ChainLines::Open(_) => AlignmentLines::default(),
        }
    }

    pub(super) fn take_invalidations(&self) -> u8 {
        self.invalidations.replace(0)
    }
}

// What a measure of the chain from one coordinator in gives.
#[derive(Clone, Copy)]
pub(super) struct MeasuredLink {
    pub(super) size: Size,
    // From the edge of the coordinator to the content of the measure policy.
    pub(super) content_offset: Point,
}

// The chain from coordinator `index` in, as one measure of the chain walks
// it: the coordinators are a slice the measure takes once.
struct CoordinatorLink<'chain, 'frame_ref, 'frame_data> {
    state: &'chain ChainState,
    nodes: LinkNodes<'chain>,
    frame: &'frame_ref CoordinatorFrame<'frame_data>,
    index: usize,
    // Where the content of the last measure of this link stands on the size
    // that the link around it saw.
    centering: Cell<Point>,
}

impl<'chain, 'frame_ref, 'frame_data> CoordinatorLink<'chain, 'frame_ref, 'frame_data> {
    fn new(
        state: &'chain ChainState,
        nodes: LinkNodes<'chain>,
        frame: &'frame_ref CoordinatorFrame<'frame_data>,
    ) -> Self {
        Self {
            state,
            nodes,
            frame,
            index: 0,
            centering: Cell::default(),
        }
    }

    // The link the coordinator of this one measures.
    fn wrapped(&self) -> Self {
        Self {
            state: self.state,
            nodes: self.nodes,
            frame: self.frame,
            index: self.index + 1,
            centering: Cell::default(),
        }
    }

    #[inline]
    fn measure_leaf(&self, constraints: Constraints) -> Size {
        match &self.frame.leaf {
            CoordinatorLeaf::Policy {
                measure_policy,
                scope,
                measurables,
            } => {
                let mut placements = match &self.frame.lines {
                    ChainLines::Open(pass) => pass.take_chain_placements(),
                    ChainLines::Local(_) => Vec::new(),
                };
                let measurement =
                    measure_policy.measure_into(*scope, *measurables, constraints, &mut placements);
                match &self.frame.lines {
                    ChainLines::Open(pass) => {
                        pass.note_chain_policy(placements, measurement.alignment_lines);
                    }
                    ChainLines::Local(lines) => lines.set(measurement.alignment_lines),
                }
                if let Some(trace) = self.frame.trace {
                    trace.policy.set(Some((constraints, measurement.size)));
                }
                measurement.size
            }
            CoordinatorLeaf::Subcompose(leaf) => leaf.measure_leaf(constraints),
        }
    }

    fn measure_from(&self, constraints: Constraints) -> MeasuredLink {
        let (index, frame, state) = (self.index, self.frame, self.state);
        let Some(super::coordinator_node::LinkNodeRef {
            source,
            measured_size,
            accumulated_offset,
        }) = self.nodes.get(index)
        else {
            return MeasuredLink {
                size: self.measure_leaf(constraints),
                content_offset: Point::default(),
            };
        };

        let wrapped = self.wrapped();
        if let Some(trace) = frame.trace {
            trace.note(index, constraints);
        }
        let mut context = LayoutNodeContext::new(frame.density);
        let measured = match source {
            LinkSource::Node(held) => held
                .borrow()
                .as_layout_node()
                .map(|layout| layout.measure(&mut context, &wrapped, constraints)),
            LinkSource::PassThrough => None,
            _ => source
                .plain_layout_and_words()
                .map(|(layout, words)| layout.measure(&words, &mut context, &wrapped, constraints)),
        };
        let bits = context.invalidations();
        if bits != 0 {
            frame.invalidations.set(frame.invalidations.get() | bits);
        }
        // A modifier that measures nothing itself passes its content's
        // measure through.
        let Some(result) = measured else {
            let content = wrapped.measure_from(constraints);
            if let Some(cell) = measured_size {
                state.place(cell, content.size);
            }
            if let Some(cell) = accumulated_offset {
                let child_accumulated = self.nodes.content_offset_from(index + 1);
                state.place(cell, child_accumulated);
            }
            return content;
        };

        if let Some(cell) = measured_size {
            state.place(cell, result.size);
        }
        let local_offset = Point {
            x: result.placement_offset_x,
            y: result.placement_offset_y,
        };
        let child_accumulated = self.nodes.content_offset_from(index + 1);
        let centering = wrapped.centering.get();
        let accumulated = Point {
            x: local_offset.x + centering.x + child_accumulated.x,
            y: local_offset.y + centering.y + child_accumulated.y,
        };
        if let Some(cell) = accumulated_offset {
            state.place(cell, accumulated);
        }
        frame.note_link(result.alignment_lines, local_offset.y);

        MeasuredLink {
            size: result.size,
            content_offset: accumulated,
        }
    }

    fn intrinsic_range_from(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        let Some(super::coordinator_node::LinkNodeRef { source, .. }) = self.nodes.get(self.index)
        else {
            return match &self.frame.leaf {
                CoordinatorLeaf::Policy {
                    measure_policy,
                    measurables,
                    ..
                } => measure_policy.intrinsic_range(*measurables, kind),
                CoordinatorLeaf::Subcompose(_) => HeldIntrinsic::exact(0.0, kind.cross()),
            };
        };
        let wrapped = self.wrapped();
        let density = self.frame.density;
        match source {
            LinkSource::Node(held) => held.borrow().as_layout_node().map_or_else(
                || wrapped.intrinsic_range(kind),
                |layout_node| layout_node.intrinsic_range(&wrapped, kind, density),
            ),
            LinkSource::PassThrough => wrapped.intrinsic_range(kind),
            _ => source.plain_layout_and_words().map_or_else(
                || wrapped.intrinsic_range(kind),
                |(layout, words)| layout.intrinsic_range(&words, &wrapped, kind, density),
            ),
        }
    }
}

impl Measurable for CoordinatorLink<'_, '_, '_> {
    fn measure(&self, constraints: Constraints) -> Placeable {
        let mut size = self.measure_from(constraints).size;
        let mut centering = Point::default();
        if let Some(centered) = Centered::of(size, constraints, self.frame.density) {
            centering = centered.offset;
            size = centered.size;
            self.frame.note_centered_offset(centering.y);
        }
        self.centering.set(centering);
        let placeable = Placeable::value(size.width, size.height, NodeId::default());
        match &self.frame.lines {
            ChainLines::Open(_) => placeable.with_alignment_lines_from(lines_of_chain_content),
            ChainLines::Local(_) => placeable,
        }
    }

    fn min_intrinsic_width(&self, height: f32) -> f32 {
        self.intrinsic_range_from(IntrinsicKind::MinWidth(height))
            .size
    }

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        self.intrinsic_range_from(IntrinsicKind::MaxWidth(height))
            .size
    }

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic_range_from(IntrinsicKind::MinHeight(width))
            .size
    }

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic_range_from(IntrinsicKind::MaxHeight(width))
            .size
    }

    fn intrinsic_range(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        self.intrinsic_range_from(kind)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Node,
    Window,
}

// Coordinator geometry outcome of a completed measure pass.
#[derive(Clone, Copy)]
pub(super) struct MeasuredGeometry {
    pub(super) moved: bool,
    pub(super) ordinal_one_fills: bool,
}

// A node's coordinators, beside what the chain's last sync and measure
// left.
#[derive(Default)]
pub(super) struct CoordinatorChain {
    state: ChainState,
    nodes: CoordinatorNodes,
}

impl CoordinatorChain {
    #[inline]
    pub(super) fn reset(&mut self) {
        self.state.reset();
        if !self.nodes.is_empty() {
            self.nodes.clear();
        }
    }

    #[inline]
    pub(super) fn cached_inputs(&self) -> ModifierChainInputs {
        let density = crate::density::density_by_id(self.state.density_id);
        let flags = self.state.flags.get();
        let offset = if (flags & CHAIN_HAS_OFFSET_BIT) != 0 {
            self.nodes.offset()
        } else {
            Point::default()
        };
        ModifierChainInputs {
            density,
            window_root: (flags & CHAIN_WINDOW_ROOT_BIT) != 0,
            offset,
            uses_chain: (flags & CHAIN_USES_CHAIN_BIT) != 0,
        }
    }

    // What the last measure through this chain, one with a coordinator that
    // is not direct, holds for: the policy's own range, then each layout
    // modifier from the innermost out turns its content's range into its own;
    // any other node passes its constraints through. A link that fixes the
    // size reads nothing of the hold inside it, which is then not asked.
    pub(super) fn measured_hold(
        &self,
        density: f32,
        policy: &dyn MeasurePolicy,
        measurables: Measurables<'_>,
        (outer_constraints, trace): (Constraints, &ChainMeasureTrace),
        outer_size: Size,
        prev_geometry: (Size, Point),
    ) -> MeasuredHold {
        let fixed = self.nodes.outermost_fixed_size();
        let mut wrapped = match trace.policy.get().filter(|_| fixed.is_none()) {
            Some((constraints, size)) => cranpose_ui_layout::WrappedHold {
                size,
                hold: policy.measure_hold(measurables, constraints, size),
            },
            None => cranpose_ui_layout::WrappedHold {
                size: self.inner_size(prev_geometry.0, prev_geometry.1),
                hold: None,
            },
        };
        if let Some(source) = self.nodes.as_one_link() {
            let hold = source.measure_hold(density, outer_constraints, outer_size, wrapped);
            wrapped = cranpose_ui_layout::WrappedHold {
                size: outer_size,
                hold,
            };
        } else if let CoordinatorNodes::Many(nodes) = &self.nodes {
            let asked = fixed.map_or(nodes.len(), |index| index + 1);
            for (index, node) in nodes[..asked].iter().enumerate().rev() {
                let (constraints, size) = match index.checked_sub(1) {
                    None => (outer_constraints, outer_size),
                    Some(index) => (trace.inside(index), node.measured_size.get()),
                };
                let hold = node
                    .source
                    .as_link()
                    .measure_hold(density, constraints, size, wrapped);
                wrapped = cranpose_ui_layout::WrappedHold { size, hold };
            }
        }
        let hold = MeasuredHold::from_option(wrapped.hold);
        if fixed.is_some() {
            hold.with_alone()
        } else {
            hold
        }
    }

    // Whether the policy's last measure through this chain ignored its
    // children's sizes. The layout modifiers around it see only its size,
    // which then stays as it is.
    pub(super) fn ignores_child_sizes(
        &self,
        runtime_state: &super::LayoutRuntimeState,
        policy: &dyn MeasurePolicy,
        measurables: Measurables<'_>,
        trace: &ChainMeasureTrace,
    ) -> bool {
        trace.policy.get().is_some_and(|(constraints, _)| {
            runtime_state.may_ignore_child_sizes(constraints)
                && policy.ignores_child_sizes(measurables, constraints)
        })
    }

    #[inline]
    pub(super) fn is_direct(&self) -> bool {
        self.state.flag(CHAIN_ALL_DIRECT_BIT)
    }

    #[inline]
    pub(super) fn is_window_root(&self) -> bool {
        self.state.flag(CHAIN_WINDOW_ROOT_BIT)
    }

    // The single layout modifier node of a chain whose layout parts are
    // pass-through up to that leaf node.
    #[inline]
    pub(super) fn single_leaf(&self) -> Option<super::coordinator_node::SingleLeaf<'_>> {
        let flags = self.state.flags.get();
        if (flags & (CHAIN_USES_CHAIN_BIT | CHAIN_ALL_DIRECT_BIT)) != CHAIN_USES_CHAIN_BIT {
            return None;
        }
        self.nodes.single_leaf()
    }

    #[inline]
    pub(super) fn nodes(&self) -> &CoordinatorNodes {
        &self.nodes
    }
    // The constraints that a direct chain gives its measure policy. `held`
    // tells which holds `exit_direct` is to make.
    #[inline]
    pub(super) fn enter_direct(
        &self,
        constraints: Constraints,
        density: f32,
        held: HeldLinks,
        leaf: &DirectIntrinsicLeaf<'_>,
    ) -> DirectEntry {
        DirectEntry::through(self, constraints, density, held, leaf)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn two_direct(&self) -> Option<&super::coordinator_node::DirectPair> {
        match &self.nodes {
            CoordinatorNodes::TwoDirect(pair) => Some(pair),
            _ => None,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn mark_moved(&self) {
        self.state.enable_flag(CHAIN_MOVED_BIT);
    }

    // Lets what the measure policy measured out through the links of
    // `entry`.
    #[inline]
    pub(super) fn exit_direct(&self, entry: &DirectEntry, measure: &mut DirectMeasure<'_>) {
        measure.leave(&self.nodes, entry);
        if measure.moved {
            self.state.enable_flag(CHAIN_MOVED_BIT);
        }
    }

    pub(super) fn intrinsic_range_from_index(
        &self,
        start_index: usize,
        leaf: &ResolvedIntrinsicLeaf<'_>,
        kind: IntrinsicKind,
    ) -> HeldIntrinsic {
        let len = match &self.nodes {
            CoordinatorNodes::Empty => 0,
            CoordinatorNodes::TwoDirect(_) => 2,
            CoordinatorNodes::Many(slice) => slice.len(),
            _ => 1,
        };
        if start_index >= len {
            return leaf.intrinsic_range(kind);
        }
        self.intrinsic_range_from_index_nested(start_index, leaf, kind)
    }

    #[cold]
    #[inline(never)]
    fn intrinsic_range_from_index_nested(
        &self,
        start_index: usize,
        leaf: &ResolvedIntrinsicLeaf<'_>,
        kind: IntrinsicKind,
    ) -> HeldIntrinsic {
        static EMPTY_POLICY: super::policies::EmptyMeasurePolicy =
            super::policies::EmptyMeasurePolicy;
        let density = crate::density::density_by_id(self.state.density_id);
        let scope = crate::density::DensityMeasureScope::new(density);
        let frame = match *leaf {
            ResolvedIntrinsicLeaf::Policy {
                policy,
                measurables,
            } => CoordinatorFrame::new_local(policy, &scope, measurables),
            ResolvedIntrinsicLeaf::Zero => {
                CoordinatorFrame::new_local(&EMPTY_POLICY, &scope, Measurables::empty())
            }
        };
        self.nodes.with_link(|nodes| {
            let mut link = CoordinatorLink::new(&self.state, nodes, &frame);
            link.index = start_index;
            link.intrinsic_range_from(kind)
        })
    }

    // Measures the chain under `constraints`, its coordinators from the
    // outermost in and then the leaf of `frame`.
    pub(super) fn measure(
        &self,
        frame: &CoordinatorFrame<'_>,
        constraints: Constraints,
    ) -> MeasuredLink {
        self.nodes.with_link(|nodes| {
            CoordinatorLink::new(&self.state, nodes, frame).measure_from(constraints)
        })
    }

    // The intrinsic size and valid cross-axis range `kind` names, of the chain
    // around the leaf of `frame`.
    pub(super) fn intrinsic_range(
        &self,
        frame: &CoordinatorFrame<'_>,
        kind: IntrinsicKind,
    ) -> HeldIntrinsic {
        self.nodes.with_link(|nodes| {
            CoordinatorLink::new(&self.state, nodes, frame).intrinsic_range_from(kind)
        })
    }

    #[inline]
    pub(super) fn try_measure_zero_size_leaf(
        &self,
        constraints: Constraints,
        hold_demand: crate::widgets::nodes::HoldDemand,
        out_hold: &mut MeasuredHold,
    ) -> Option<(Size, Option<Size>)> {
        use super::{coordinator_node::DirectLayoutKind, policies::empty_layout_hold};
        use crate::{modifier_nodes::SizeElement, widgets::nodes::HoldDemand};

        let flags = self.state.flags.get();
        if (flags & CHAIN_HAS_OFFSET_BIT) != 0 {
            return None;
        }
        let ask_hold = hold_demand != HoldDemand::Skip;
        if (flags & CHAIN_USES_CHAIN_BIT) == 0 {
            let (width, height) = constraints.constrain(0.0, 0.0);
            let size = Size { width, height };
            *out_hold = MeasuredHold::from_option(
                ask_hold
                    .then(|| empty_layout_hold(constraints, size))
                    .flatten(),
            );
            return Some((size, None));
        }
        if (flags & CHAIN_ALL_DIRECT_BIT) == 0 {
            return None;
        }
        let CoordinatorNodes::OneDirect {
            kind: DirectLayoutKind::Size,
            words,
            ..
        } = &self.nodes
        else {
            return None;
        };
        if let Some(target) = SizeElement::fixed_prepared_size(words)
            && constraints.min_width <= constraints.max_width
            && constraints.min_height <= constraints.max_height
        {
            use cranpose_ui_graphics::float::within;
            let size = Size {
                width: within(target.width, constraints.min_width, constraints.max_width),
                height: within(
                    target.height,
                    constraints.min_height,
                    constraints.max_height,
                ),
            };
            *out_hold = if ask_hold && size == target {
                MeasuredHold::SizedAlone
            } else {
                MeasuredHold::None
            };
            return Some((size, Some(size)));
        }
        Some(self.measure_zero_size_element(words, constraints, ask_hold, out_hold))
    }

    #[cold]
    #[inline(never)]
    fn measure_zero_size_element(
        &self,
        words: &[u32],
        constraints: Constraints,
        ask_hold: bool,
        out_hold: &mut MeasuredHold,
    ) -> (Size, Option<Size>) {
        use cranpose_foundation::{PlainElement, PlainLayout};

        use super::policies::empty_layout_hold;
        use crate::modifier_nodes::SizeElement;

        let element = SizeElement::from_words(words);
        let inner = element.inner_constraints_prepared(constraints);
        let (iw, ih) = inner.constrain(0.0, 0.0);
        let inner_size = Size {
            width: iw,
            height: ih,
        };
        let size = element.place_size_prepared(inner, inner_size);
        *out_hold = if ask_hold {
            let alone = element.holds_alone();
            let policy_hold = (!alone)
                .then(|| empty_layout_hold(inner, inner_size))
                .flatten();
            let hold = if policy_hold.is_none() && !alone {
                None
            } else {
                let density = crate::density::density_by_id(self.state.density_id).density();
                element.measure_hold(
                    density,
                    constraints,
                    size,
                    cranpose_ui_layout::WrappedHold {
                        size: inner_size,
                        hold: policy_hold,
                    },
                )
            };
            let measured = MeasuredHold::from_option(hold);
            if alone {
                measured.with_alone()
            } else {
                measured
            }
        } else {
            MeasuredHold::None
        };
        (size, Some(inner_size))
    }

    // Notes the measured size of a chain accepted by `single_leaf`,
    // updating coordinator geometry and returning whether any coordinator moved.
    #[inline]
    pub(super) fn note_single_leaf_geometry(&self, prev: (Size, Point), size: Size) -> bool {
        if !matches!(self.nodes, CoordinatorNodes::Many(_))
            && (prev.1.x.to_bits() | prev.1.y.to_bits()) == 0
            && self.state.flag(CHAIN_USES_CHAIN_BIT)
        {
            return self.state.note_zero_inner_placed();
        }
        self.note_single_leaf_geometry_slow(prev, size)
    }

    #[cold]
    #[inline(never)]
    fn note_single_leaf_geometry_slow(&self, prev: (Size, Point), size: Size) -> bool {
        if let CoordinatorNodes::Many(nodes) = &self.nodes {
            if let Some((first, rest)) = nodes.split_first() {
                self.state
                    .place(&first.accumulated_offset, Point::default());
                for node in rest {
                    self.state.place(&node.measured_size, size);
                    self.state.place(&node.accumulated_offset, Point::default());
                }
            }
            return self.take_moved();
        }
        self.note_measured_geometry(prev, (size, Point::default()), None);
        self.take_moved()
    }

    // Notes the outer size, content offset and measured leaf size of a pass,
    // returning whether any coordinator moved and whether coordinator ordinal 1
    // fills the node's own stored size.
    #[inline]
    pub(super) fn finish_measured_geometry(
        &self,
        prev: (Size, Point),
        next: (Size, Point),
        inner_size: Option<Size>,
    ) -> MeasuredGeometry {
        let flags = self.state.flags.get();
        if (flags & CHAIN_USES_CHAIN_BIT) == 0 {
            let moved = (flags & CHAIN_MOVED_BIT) != 0;
            self.state
                .flags
                .set((flags | CHAIN_PLACED_BIT) & !CHAIN_MOVED_BIT);
            let ordinal_one_fills = self.state.revision != 0
                && (flags & CHAIN_HAS_OFFSET_BIT) == 0
                && self.state.trailing_pass_through >= 1;
            return MeasuredGeometry {
                moved,
                ordinal_one_fills,
            };
        }
        self.finish_used_chain_geometry(flags, prev, next, inner_size)
    }

    #[inline(never)]
    fn finish_used_chain_geometry(
        &self,
        flags: u8,
        prev: (Size, Point),
        next: (Size, Point),
        inner_size: Option<Size>,
    ) -> MeasuredGeometry {
        if !matches!(self.nodes, CoordinatorNodes::Many(_))
            && let Some(inner) = inner_size
            && prev.0 != next.0
        {
            self.state
                .store_inner_size_placed(flags, next.0, next.1, inner);
            let ordinal_one_fills = self.state.revision != 0
                && (flags & CHAIN_HAS_OFFSET_BIT) == 0
                && match &self.nodes {
                    CoordinatorNodes::OneDirect { .. }
                    | CoordinatorNodes::OneNode { .. }
                    | CoordinatorNodes::OneTextSlab(_)
                    | CoordinatorNodes::OnePlainSmall { .. }
                    | CoordinatorNodes::OnePlainLarge { .. }
                    | CoordinatorNodes::OnePassThrough(_) => {
                        (next.1.x.to_bits() | next.1.y.to_bits()) == 0
                            && same_size_bits(inner, next.0)
                    }
                    CoordinatorNodes::TwoDirect(pair) => {
                        let inner_size = pair.inner_measured_size().get();
                        same_size_bits(inner_size, next.0) && pair.has_zero_outer_offset()
                    }
                    _ => false,
                };
            return MeasuredGeometry {
                moved: false,
                ordinal_one_fills,
            };
        }
        self.finish_measured_geometry_slow(prev, next, inner_size)
    }

    #[inline(never)]
    fn finish_measured_geometry_slow(
        &self,
        prev: (Size, Point),
        next: (Size, Point),
        inner_size: Option<Size>,
    ) -> MeasuredGeometry {
        self.note_measured_geometry(prev, next, inner_size);
        let moved = self.take_moved();
        let ordinal_one_fills = self.ordinal_one_fills_node(next.0, next.1);
        MeasuredGeometry {
            moved,
            ordinal_one_fills,
        }
    }

    // Notes the outer size, content offset and measured leaf size of a pass,
    // flagging coordinator movement and spilling asymmetric inner sizes.
    #[inline]
    pub(super) fn note_measured_geometry(
        &self,
        prev: (Size, Point),
        next: (Size, Point),
        inner_size: Option<Size>,
    ) {
        if !self.state.flag(CHAIN_USES_CHAIN_BIT) {
            return;
        }
        if let CoordinatorNodes::Many(nodes) = &self.nodes {
            if let (Some(outermost), Some(inner)) = (nodes.first(), inner_size) {
                self.state.place(&outermost.measured_size, inner);
            }
            return;
        }
        if prev.1 != next.1 {
            self.state.enable_flag(CHAIN_MOVED_BIT);
        }
        let prev_inner = self.state.inner_size(prev.0, prev.1);
        let next_inner = if let Some(inner) = inner_size {
            if prev_inner != inner {
                self.state.enable_flag(CHAIN_MOVED_BIT);
            }
            inner
        } else {
            prev_inner
        };
        self.state.store_inner_size(next.0, next.1, next_inner);
    }

    // The size of what the chain wraps, as the last measure left it, for a
    // node of size `outer`.
    fn inner_size(&self, outer: Size, content_offset: Point) -> Size {
        match &self.nodes {
            CoordinatorNodes::Many(nodes) => nodes
                .first()
                .map_or_default(|outermost| outermost.measured_size.get()),
            _ => self.state.inner_size(outer, content_offset),
        }
    }

    pub(super) fn take_moved(&self) -> bool {
        let moved = self.state.flag(CHAIN_MOVED_BIT);
        self.state
            .flags
            .set((self.state.flags.get() | CHAIN_PLACED_BIT) & !CHAIN_MOVED_BIT);
        moved
    }

    // Whether `placed_rect(1, node_size, || content_offset)` is guaranteed to
    // return `Some(Rect::from_size(node_size))`.
    #[inline]
    fn ordinal_one_fills_node(&self, node_size: Size, content_offset: Point) -> bool {
        if self.state.revision == 0
            || !self.state.flag(CHAIN_PLACED_BIT)
            || self.state.flag(CHAIN_HAS_OFFSET_BIT)
        {
            return false;
        }
        if !self.state.flag(CHAIN_USES_CHAIN_BIT) {
            return self.state.trailing_pass_through >= 1;
        }
        match &self.nodes {
            CoordinatorNodes::OneDirect { .. }
            | CoordinatorNodes::OneNode { .. }
            | CoordinatorNodes::OneTextSlab(_)
            | CoordinatorNodes::OnePlainSmall { .. }
            | CoordinatorNodes::OnePlainLarge { .. }
            | CoordinatorNodes::OnePassThrough(_) => {
                if (content_offset.x.to_bits() | content_offset.y.to_bits()) != 0 {
                    return false;
                }
                let inner = self.state.inner_size(node_size, content_offset);
                inner.width.to_bits() == node_size.width.to_bits()
                    && inner.height.to_bits() == node_size.height.to_bits()
            }
            CoordinatorNodes::TwoDirect(pair) => {
                let inner_size = pair.inner_measured_size().get();
                inner_size.width.to_bits() == node_size.width.to_bits()
                    && inner_size.height.to_bits() == node_size.height.to_bits()
                    && pair.has_zero_outer_offset()
            }
            _ => false,
        }
    }

    // Where the last measure put the coordinator `ordinal`, relative to the
    // node drawn at its offset: for each layout modifier, from the outermost
    // in, where it was placed and its size, then the node's content. A node
    // of `node_size` without layout modifiers has its content alone, which
    // fills it. `None` before a measure placed them.
    pub(super) fn placed_rect(
        &self,
        ordinal: usize,
        node_size: Size,
        content_offset: impl Fn() -> Point,
    ) -> Option<GeometryRect> {
        if self.state.revision == 0 || !self.state.flag(CHAIN_PLACED_BIT) {
            return None;
        }
        let trailing = usize::from(self.state.trailing_pass_through);
        if !self.state.flag(CHAIN_USES_CHAIN_BIT) {
            return (ordinal <= trailing).then(|| GeometryRect::from_size(node_size));
        }
        let offset = if self.state.flag(CHAIN_HAS_OFFSET_BIT) {
            self.nodes.offset()
        } else {
            Point::default()
        };
        self.nodes
            .placed_rect(ordinal, (node_size, offset), trailing, || {
                let content_offset = content_offset();
                (content_offset, self.inner_size(node_size, content_offset))
            })
    }
}
