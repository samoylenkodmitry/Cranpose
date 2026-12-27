// A layout node's chain of coordinators: its layout modifiers, each
// measuring the next and the last its measure policy, with the sizes and
// offsets each measure leaves on them.
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{NodeCapabilities, PlainIntrinsic, PrepareAt};
use cranpose_ui_layout::{AlignmentLines, Constraints, Measurables, MeasurePolicy};
use smallvec::SmallVec;

use super::{
    LayoutBuilderState, LayoutNodeContext, ModifierChainInputs,
    alignment_line_reads::lines_of_chain_content,
    apparent_size::Centered,
    chain_state::{
        CHAIN_ALL_DIRECT_BIT, CHAIN_HAS_OFFSET_BIT, CHAIN_MOVED_BIT, CHAIN_PLACED_BIT,
        CHAIN_USES_CHAIN_BIT, CHAIN_WINDOW_ROOT_BIT, ChainState, REVISION_OVERFLOW,
    },
    coordinator_node::{
        CoordinatorNodes, Found, LinkNodes, LinkSource, collect_packed_layouts,
        try_build_packed_nodes,
    },
    core::{Measurable, Placeable},
    direct_chain::{DirectEntry, DirectIntrinsicLeaf, DirectMeasure, HeldLinks},
    policy_intrinsic,
};
use crate::{
    modifier::{Point, Rect as GeometryRect, Size},
    modifier_nodes::OffsetElement,
    widgets::nodes::{IntrinsicKind, LayoutNode, MeasuredHold},
};

/// The intrinsic size `kind` names, of a measurable.
fn measurable_intrinsic(measurable: &dyn Measurable, kind: IntrinsicKind) -> f32 {
    match kind {
        IntrinsicKind::MinWidth(height) => measurable.min_intrinsic_width(height),
        IntrinsicKind::MaxWidth(height) => measurable.max_intrinsic_width(height),
        IntrinsicKind::MinHeight(width) => measurable.min_intrinsic_height(width),
        IntrinsicKind::MaxHeight(width) => measurable.max_intrinsic_height(width),
    }
}

/// The intrinsic size `kind` names, of a layout modifier around `wrapped`.
fn layout_modifier_intrinsic(
    node: &dyn cranpose_foundation::LayoutModifierNode,
    wrapped: &dyn Measurable,
    kind: IntrinsicKind,
    density: f32,
) -> f32 {
    match kind {
        IntrinsicKind::MinWidth(height) => node.min_intrinsic_width(wrapped, height, density),
        IntrinsicKind::MaxWidth(height) => node.max_intrinsic_width(wrapped, height, density),
        IntrinsicKind::MinHeight(width) => node.min_intrinsic_height(wrapped, width, density),
        IntrinsicKind::MaxHeight(width) => node.max_intrinsic_height(wrapped, width, density),
    }
}

fn plain_intrinsic(kind: IntrinsicKind) -> PlainIntrinsic {
    match kind {
        IntrinsicKind::MinWidth(height) => PlainIntrinsic::MinWidth(height),
        IntrinsicKind::MaxWidth(height) => PlainIntrinsic::MaxWidth(height),
        IntrinsicKind::MinHeight(width) => PlainIntrinsic::MinHeight(width),
        IntrinsicKind::MaxHeight(width) => PlainIntrinsic::MaxHeight(width),
    }
}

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

    fn intrinsic_from(&self, kind: IntrinsicKind) -> f32 {
        let Some(super::coordinator_node::LinkNodeRef { source, .. }) = self.nodes.get(self.index)
        else {
            return match &self.frame.leaf {
                CoordinatorLeaf::Policy {
                    measure_policy,
                    measurables,
                    ..
                } => policy_intrinsic(*measure_policy, *measurables, kind),
                CoordinatorLeaf::Subcompose(_) => 0.0,
            };
        };
        let wrapped = self.wrapped();
        let density = self.frame.density;
        match source {
            LinkSource::Node(held) => held.borrow().as_layout_node().map_or_else(
                || measurable_intrinsic(&wrapped, kind),
                |layout_node| layout_modifier_intrinsic(layout_node, &wrapped, kind, density),
            ),
            LinkSource::PassThrough => measurable_intrinsic(&wrapped, kind),
            _ => source.plain_layout_and_words().map_or_else(
                || measurable_intrinsic(&wrapped, kind),
                |(layout, words)| {
                    layout.intrinsic(&words, &wrapped, plain_intrinsic(kind), density)
                },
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
        self.intrinsic_from(IntrinsicKind::MinWidth(height))
    }

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        self.intrinsic_from(IntrinsicKind::MaxWidth(height))
    }

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic_from(IntrinsicKind::MinHeight(width))
    }

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        self.intrinsic_from(IntrinsicKind::MaxHeight(width))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Node,
    Window,
}

// A node's coordinators, beside what the chain's last sync and measure
// left.
#[derive(Default)]
pub(super) struct CoordinatorChain {
    state: ChainState,
    nodes: CoordinatorNodes,
}

impl CoordinatorChain {
    pub(super) fn sync(&mut self, node: &LayoutNode) {
        let density_id = node.density_id();
        let density = crate::density::density_by_id(density_id);
        let chain = node.modifier_chain();
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision().map_or(0, std::num::NonZeroU32::get);
        if self
            .try_sync_cached(density_id, density, chain, at, revision)
            .is_some()
        {
            return;
        }
        let root = if node.is_window_root() {
            RootKind::Window
        } else {
            RootKind::Node
        };
        let _inputs = self.walk_and_cache(chain, root, (density_id, density), at, revision);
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

    pub(super) fn sync_subcompose(
        &mut self,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
    ) -> ModifierChainInputs {
        let density_id = crate::density::intern_density(density);
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision().map_or(0, std::num::NonZeroU32::get);
        if let Some(inputs) = self.try_sync_cached(density_id, density, chain, at, revision) {
            return inputs;
        }
        self.walk_and_cache(chain, RootKind::Node, (density_id, density), at, revision)
    }

    #[inline]
    fn try_sync_cached(
        &mut self,
        density_id: u16,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
        at: PrepareAt,
        revision: u32,
    ) -> Option<ModifierChainInputs> {
        // A walk reads every entry, so it takes the changes too.
        let changed = chain.take_changed_in_place();
        let synced = self.state.synced_inputs()?;
        if synced.revision == REVISION_OVERFLOW
            || synced.revision != revision
            || synced.density_id != density_id
        {
            return None;
        }
        // Values changed in place: the entries stand where they were,
        // and the coordinators of those entries take their words again.
        if changed != 0 {
            self.read_changed(chain.chain(), changed, at);
        }
        let offset = if self.state.flag(CHAIN_HAS_OFFSET_BIT) {
            self.nodes.offset()
        } else {
            Point::default()
        };
        Some(synced.inputs(density, offset))
    }

    // Out of line: steady-state syncs hit the cached revision and never walk.
    #[inline(never)]
    fn walk_and_cache(
        &mut self,
        chain: &crate::modifier::ModifierChainHandle,
        root: RootKind,
        (density_id, density): (u16, crate::density::Density),
        at: PrepareAt,
        revision: u32,
    ) -> ModifierChainInputs {
        let inputs = self.walk(chain, root, density, at);
        self.state.set_synced(revision, density_id, inputs);
        // Other modifiers may place other coordinators.
        self.state.enable_flag(CHAIN_MOVED_BIT);
        inputs
    }

    // Out of line: most syncs find nothing changed.
    #[inline(never)]
    fn read_changed(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        changed: u64,
        at: PrepareAt,
    ) {
        let prev_offset = (self.nodes.is_one() && self.state.flag(CHAIN_HAS_OFFSET_BIT))
            .then(|| self.nodes.offset());
        self.nodes.read_changed(chain, changed, at);
        if let Some(prev) = prev_offset
            && self.nodes.offset() != prev
        {
            self.state.enable_flag(CHAIN_MOVED_BIT);
        }
    }

    // Out of line: steady-state syncs hit the cached revision and never walk.
    #[inline(never)]
    fn walk(
        &mut self,
        chain_handle: &crate::modifier::ModifierChainHandle,
        root: RootKind,
        density: crate::density::Density,
        at: PrepareAt,
    ) -> ModifierChainInputs {
        let mut inputs = ModifierChainInputs {
            density,
            window_root: root == RootKind::Window,
            offset: Point::default(),
            uses_chain: false,
        };
        if !chain_handle.has_layout_nodes() {
            self.nodes.clear();
            self.state.trailing_pass_through = 0;
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return inputs;
        }

        let chain = chain_handle.chain();
        let packed = crate::modifier::packed_chain::packed_of_chain(chain);
        if self.nodes.is_empty()
            && let Some(packed) = packed
            && let Some((nodes, offset)) = try_build_packed_nodes(packed, at)
        {
            self.nodes = nodes;
            self.state.trailing_pass_through = 0;
            inputs.offset = offset;
            inputs.uses_chain = !self.nodes.is_empty();
            self.sync_node_flags();
            return inputs;
        }
        if self.nodes.is_empty()
            && chain.is_single_node()
            && let Some(node) = chain.get_node_rc(0)
        {
            if node.borrow().as_layout_node().is_some() {
                self.nodes = CoordinatorNodes::OneNode {
                    index: 0,
                    node: Rc::clone(node),
                };
                self.state.trailing_pass_through = 0;
                inputs.uses_chain = true;
            } else {
                self.state.trailing_pass_through = 1;
            }
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return inputs;
        }
        // The layout modifiers of the chain in order, with their entries,
        // which a rebuild reads again: a chain holds a few.
        let mut layouts: SmallVec<[(usize, Found<'_>); 8]> = SmallVec::new();
        if let Some(packed) = packed {
            collect_packed_layouts(packed, at, &mut layouts, &mut inputs.offset);
        } else {
            chain.for_each_forward_matching(NodeCapabilities::LAYOUT, |node_ref| {
                let Some(index) = node_ref.entry_index() else {
                    return;
                };
                if let Some(found) = Found::at(chain, index, &node_ref) {
                    layouts.push((index, found));
                }
                if let Some(offset) = node_ref.plain::<OffsetElement>() {
                    let delta = offset.placed(at);
                    inputs.offset.x += delta.x;
                    inputs.offset.y += delta.y;
                }
            });
        }

        let mut trailing = 0_u8;
        while trailing < u8::MAX && matches!(layouts.last(), Some((_, Found::PassThrough))) {
            layouts.pop();
            trailing += 1;
        }
        self.state.trailing_pass_through = trailing;
        inputs.uses_chain = !layouts.is_empty();
        if !inputs.uses_chain {
            self.nodes.clear();
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
            return inputs;
        }
        if self.nodes.is_empty() || !self.nodes.takes_all(&layouts, at) {
            self.nodes.rebuild(&layouts, at);
        }
        self.sync_node_flags();
        inputs
    }

    #[inline]
    fn sync_node_flags(&mut self) {
        if self.nodes.all_direct() {
            self.state.enable_flag(CHAIN_ALL_DIRECT_BIT);
        } else {
            self.state.clear_flag(CHAIN_ALL_DIRECT_BIT);
        }
        if self.nodes.has_offset() {
            self.state.enable_flag(CHAIN_HAS_OFFSET_BIT);
        } else {
            self.state.clear_flag(CHAIN_HAS_OFFSET_BIT);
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
        MeasuredHold {
            hold: wrapped.hold,
            alone: fixed.is_some(),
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
    pub(super) fn single_leaf_layout_node(
        &self,
    ) -> Option<&Rc<RefCell<dyn cranpose_foundation::ModifierNode>>> {
        let flags = self.state.flags.get();
        if (flags & (CHAIN_USES_CHAIN_BIT | CHAIN_ALL_DIRECT_BIT)) != CHAIN_USES_CHAIN_BIT {
            return None;
        }
        self.nodes.single_leaf_layout_node()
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

    // Lets what the measure policy measured out through the links of
    // `entry`.
    #[inline]
    pub(super) fn exit_direct(&self, entry: &DirectEntry, measure: &mut DirectMeasure) {
        measure.leave(&self.nodes, entry);
        if measure.moved {
            self.state.enable_flag(CHAIN_MOVED_BIT);
        }
    }

    pub(super) fn intrinsic_from_index(
        &self,
        start_index: usize,
        leaf: &DirectIntrinsicLeaf<'_>,
        kind: IntrinsicKind,
    ) -> f32 {
        let len = match &self.nodes {
            CoordinatorNodes::Empty => 0,
            CoordinatorNodes::TwoDirect(_) => 2,
            CoordinatorNodes::Many(slice) => slice.len(),
            _ => 1,
        };
        if start_index >= len {
            return leaf.intrinsic(kind);
        }
        self.intrinsic_from_index_nested(start_index, leaf, kind)
    }

    #[cold]
    #[inline(never)]
    fn intrinsic_from_index_nested(
        &self,
        start_index: usize,
        leaf: &DirectIntrinsicLeaf<'_>,
        kind: IntrinsicKind,
    ) -> f32 {
        static EMPTY_POLICY: super::policies::EmptyMeasurePolicy =
            super::policies::EmptyMeasurePolicy;
        let density = crate::density::density_by_id(self.state.density_id);
        let scope = crate::density::DensityMeasureScope::new(density);
        let frame = match *leaf {
            DirectIntrinsicLeaf::Policy {
                policy,
                measurables,
            } => CoordinatorFrame::new_local(policy, &scope, measurables),
            DirectIntrinsicLeaf::Zero => {
                CoordinatorFrame::new_local(&EMPTY_POLICY, &scope, Measurables::empty())
            }
        };
        self.nodes.with_link(|nodes| {
            let mut link = CoordinatorLink::new(&self.state, nodes, &frame);
            link.index = start_index;
            link.intrinsic_from(kind)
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

    // The intrinsic size `kind` names, of the chain around the leaf of
    // `frame`.
    pub(super) fn intrinsic(&self, frame: &CoordinatorFrame<'_>, kind: IntrinsicKind) -> f32 {
        self.nodes
            .with_link(|nodes| CoordinatorLink::new(&self.state, nodes, frame).intrinsic_from(kind))
    }

    // Notes the measured size of a chain accepted by `single_leaf_layout_node`,
    // updating coordinator geometry and returning whether any coordinator moved.
    #[inline]
    pub(super) fn note_single_leaf_geometry(&self, prev: (Size, Point), size: Size) -> bool {
        if let CoordinatorNodes::Many(nodes) = &self.nodes {
            if let Some((first, rest)) = nodes.split_first() {
                self.state
                    .place(&first.accumulated_offset, Point::default());
                for node in rest {
                    self.state.place(&node.measured_size, size);
                    self.state.place(&node.accumulated_offset, Point::default());
                }
            }
        } else {
            self.note_measured_geometry(prev, (size, Point::default()), None);
        }
        self.take_moved()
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

    pub(super) fn clear_rare_inner_size(&self) {
        self.state.clear_rare_inner_size();
    }

    pub(super) fn take_moved(&self) -> bool {
        let moved = self.state.flag(CHAIN_MOVED_BIT);
        self.state
            .flags
            .set((self.state.flags.get() | CHAIN_PLACED_BIT) & !CHAIN_MOVED_BIT);
        moved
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
