// A layout node's chain of coordinators: its layout modifiers, each
// measuring the next and the last its measure policy, with the sizes and
// offsets each measure leaves on them.
use std::cell::{Cell, RefCell};

use cranpose_core::NodeId;
use cranpose_foundation::{NodeCapabilities, PlainElement, PlainIntrinsic, PrepareAt};
use cranpose_ui_layout::{AlignmentLines, Constraints, Measurables, MeasurePolicy, Placement};
use smallvec::SmallVec;

use super::{
    LayoutNodeContext, ModifierChainInputs,
    coordinator_node::{
        CoordinatorNode, CoordinatorNodes, DirectLayoutKind, DirectPair, Found, LinkNodes,
        LinkSource, collect_packed_layouts,
    },
    core::{Measurable, Placeable},
    inherited_alignment_lines,
    layout_child_measurable::LayoutChildMeasurable,
    policy_intrinsic,
};
use crate::{
    modifier::{Point, Rect as GeometryRect, Size},
    modifier_nodes::{
        FillElement, FractionalOffsetElement, OffsetElement, PaddingElement, SizeElement,
    },
    widgets::nodes::{IntrinsicKind, LayoutNode},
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
    fn measure_leaf(&self, chain: &ChainState, constraints: Constraints) -> Placeable;
}

enum CoordinatorLeaf<'a> {
    Policy {
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
        child_states: &'a [LayoutChildMeasurable],
        placements: RefCell<&'a mut Vec<Placement>>,
        placement_indices: RefCell<&'a mut Vec<usize>>,
    },
    Subcompose(&'a dyn SubcomposeCoordinatorLeaf),
}

// Constraints passed to each coordinator and the measure policy during one
// measure pass. Kept on the stack for the duration of that measure.
#[derive(Default)]
pub(crate) struct ChainMeasureTrace {
    node_constraints: SmallVec<[Constraints; 4]>,
    inner_constraints: Option<Constraints>,
}

impl ChainMeasureTrace {
    fn set_node(&mut self, index: usize, constraints: Constraints) {
        while self.node_constraints.len() <= index {
            self.node_constraints.push(Constraints::tight(0.0, 0.0));
        }
        self.node_constraints[index] = constraints;
    }

    fn node(&self, index: usize) -> Constraints {
        self.node_constraints
            .get(index)
            .copied()
            .unwrap_or_else(|| Constraints::tight(0.0, 0.0))
    }
}

pub(super) struct CoordinatorFrame<'a> {
    density: f32,
    invalidations: Cell<u8>,
    trace: Option<&'a RefCell<ChainMeasureTrace>>,
    leaf: CoordinatorLeaf<'a>,
}

impl<'a> CoordinatorFrame<'a> {
    pub(super) fn new(
        measure_policy: &'a dyn MeasurePolicy,
        scope: &'a dyn cranpose_ui_layout::MeasureScope,
        measurables: Measurables<'a>,
        child_states: &'a [LayoutChildMeasurable],
        placements: &'a mut Vec<Placement>,
        placement_indices: &'a mut Vec<usize>,
    ) -> Self {
        let density = scope.density();
        Self {
            density,
            invalidations: Cell::new(0),
            trace: None,
            leaf: CoordinatorLeaf::Policy {
                measure_policy,
                scope,
                measurables,
                child_states,
                placements: RefCell::new(placements),
                placement_indices: RefCell::new(placement_indices),
            },
        }
    }

    pub(super) fn with_trace(mut self, trace: &'a RefCell<ChainMeasureTrace>) -> Self {
        self.trace = Some(trace);
        self
    }

    pub(super) fn for_subcompose(density: f32, leaf: &'a dyn SubcomposeCoordinatorLeaf) -> Self {
        Self {
            density,
            invalidations: Cell::new(0),
            trace: None,
            leaf: CoordinatorLeaf::Subcompose(leaf),
        }
    }

    pub(super) fn take_invalidations(&self) -> u8 {
        self.invalidations.replace(0)
    }
}

// The chain from coordinator `index` in, as one measure of the chain walks
// it: the coordinators are a slice the measure takes once.
struct CoordinatorLink<'chain, 'frame_ref, 'frame_data> {
    state: &'chain ChainState,
    nodes: LinkNodes<'chain>,
    frame: &'frame_ref CoordinatorFrame<'frame_data>,
    index: usize,
    alignment_lines: Cell<AlignmentLines>,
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
            alignment_lines: Cell::default(),
        }
    }

    // The link the coordinator of this one measures.
    fn wrapped(&self) -> Self {
        Self {
            state: self.state,
            nodes: self.nodes,
            frame: self.frame,
            index: self.index + 1,
            alignment_lines: Cell::default(),
        }
    }

    #[inline]
    fn measure_leaf(&self, constraints: Constraints) -> Placeable {
        match &self.frame.leaf {
            CoordinatorLeaf::Policy {
                measure_policy,
                scope,
                measurables,
                child_states,
                placements,
                placement_indices,
            } => {
                let mut placements = placements.borrow_mut();
                let measurement =
                    measure_policy.measure_into(*scope, *measurables, constraints, &mut placements);
                self.state.record_leaf(measurement.size);
                if let Some(trace) = self.frame.trace {
                    trace.borrow_mut().inner_constraints = Some(constraints);
                }
                Placeable::value(
                    measurement.size.width,
                    measurement.size.height,
                    NodeId::default(),
                )
                .with_alignment_lines(
                    inherited_alignment_lines(
                        child_states,
                        &placements,
                        &mut placement_indices.borrow_mut(),
                    )
                    .with_overrides(measurement.alignment_lines),
                )
            }
            CoordinatorLeaf::Subcompose(leaf) => leaf.measure_leaf(self.state, constraints),
        }
    }

    fn measure_from(&self, constraints: Constraints) -> Placeable {
        let (index, frame, state) = (self.index, self.frame, self.state);
        let Some(super::coordinator_node::LinkNodeRef {
            source,
            measured_size,
            accumulated_offset,
        }) = self.nodes.get(index)
        else {
            return self.measure_leaf(constraints);
        };

        let wrapped = self.wrapped();
        if let Some(trace) = frame.trace {
            trace.borrow_mut().set_node(index, constraints);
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
            let placeable = wrapped.measure(constraints);
            if let Some(cell) = measured_size {
                state.place(
                    cell,
                    Size {
                        width: placeable.width(),
                        height: placeable.height(),
                    },
                );
            }
            if let Some(cell) = accumulated_offset {
                let child_accumulated = self.nodes.content_offset_from(index + 1);
                state.place(cell, child_accumulated);
            }
            return placeable;
        };

        if let Some(cell) = measured_size {
            state.place(cell, result.size);
        }
        let local_offset = Point {
            x: result.placement_offset_x,
            y: result.placement_offset_y,
        };
        let child_accumulated = self.nodes.content_offset_from(index + 1);
        let accumulated = Point {
            x: local_offset.x + child_accumulated.x,
            y: local_offset.y + child_accumulated.y,
        };
        if let Some(cell) = accumulated_offset {
            state.place(cell, accumulated);
        }

        Placeable::value_with_offset(
            result.size.width,
            result.size.height,
            NodeId::default(),
            (accumulated.x, accumulated.y),
        )
        .with_alignment_lines(
            wrapped
                .alignment_lines
                .get()
                .translated(local_offset.y)
                .with_overrides(result.alignment_lines),
        )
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
        let placeable = self.measure_from(constraints);
        self.alignment_lines.set(placeable.alignment_lines());
        placeable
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

// What a walk of a chain gave, with the chain revision it read: the inputs
// but the density, which the node holds, and the density's scale, which
// put the offsets on the device grid.
const REVISION_OVERFLOW: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct SyncedInputs {
    revision: u32,
    scale_id: u16,
    window_root: bool,
    uses_chain: bool,
}

impl SyncedInputs {
    fn inputs(self, density: crate::density::Density, offset: Point) -> ModifierChainInputs {
        ModifierChainInputs {
            density,
            window_root: self.window_root,
            offset,
            uses_chain: self.uses_chain,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Node,
    Window,
}

const CHAIN_ALL_DIRECT_BIT: u8 = 1 << 0;
const CHAIN_PLACED_BIT: u8 = 1 << 1;
const CHAIN_MOVED_BIT: u8 = 1 << 2;
const CHAIN_SYNCED_BIT: u8 = 1 << 3;
const CHAIN_WINDOW_ROOT_BIT: u8 = 1 << 4;
const CHAIN_USES_CHAIN_BIT: u8 = 1 << 5;
const CHAIN_HAS_OFFSET_BIT: u8 = 1 << 6;

// A node's coordinators, beside what the chain's last sync and measure
// left.
#[derive(Default)]
pub(super) struct CoordinatorChain {
    state: ChainState,
    nodes: CoordinatorNodes,
}

#[derive(Default)]
pub(super) struct ChainState {
    // The chain revision the nodes were last synced at (or `REVISION_OVERFLOW`
    // past 2^32 - 1 updates, which forces a safe re-walk).
    revision: u32,
    // The size the node's own measure policy measured its content at.
    inner_size: Cell<Size>,
    // Interned pixel scale (`0` = `1.0_f32`) the offsets were snapped against.
    scale_id: u16,
    // Trailing pass-through layout-capable entries share the inner content
    // coordinator rect, so they need no per-frame coordinator node.
    trailing_pass_through: u8,
    flags: Cell<u8>,
}

const _: () = assert!(
    size_of::<ChainState>() <= 16,
    "ChainState stays at most 16 B"
);

impl ChainState {
    #[inline]
    fn synced_inputs(&self) -> Option<SyncedInputs> {
        self.flag(CHAIN_SYNCED_BIT).then(|| SyncedInputs {
            revision: self.revision,
            scale_id: self.scale_id,
            window_root: self.flag(CHAIN_WINDOW_ROOT_BIT),
            uses_chain: self.flag(CHAIN_USES_CHAIN_BIT),
        })
    }

    fn set_synced(&mut self, revision: u64, inputs: ModifierChainInputs) {
        self.revision = u32::try_from(revision)
            .ok()
            .filter(|&rev| rev != REVISION_OVERFLOW)
            .unwrap_or(REVISION_OVERFLOW);
        self.scale_id = crate::density::intern_scale(inputs.density.density());
        self.set_flag(CHAIN_SYNCED_BIT, true);
        self.set_flag(CHAIN_WINDOW_ROOT_BIT, inputs.window_root);
        self.set_flag(CHAIN_USES_CHAIN_BIT, inputs.uses_chain);
    }

    fn set_flag(&self, bit: u8, value: bool) {
        let current = self.flags.get();
        self.flags
            .set(if value { current | bit } else { current & !bit });
    }

    fn flag(&self, bit: u8) -> bool {
        (self.flags.get() & bit) != 0
    }

    // Sets a size or an offset the coordinators' rects come from, noting a
    // coordinator that moved: a layer bounded by an inner coordinator
    // changes when that coordinator does, though the node's size may not.
    fn place<T: Copy + PartialEq>(&self, cell: &Cell<T>, value: T) {
        if cell.replace(value) != value {
            self.set_flag(CHAIN_MOVED_BIT, true);
        }
    }

    pub(super) fn record_leaf(&self, size: Size) {
        self.place(&self.inner_size, size);
    }
}

impl CoordinatorChain {
    pub(super) fn sync(&mut self, node: &LayoutNode) -> ModifierChainInputs {
        let density = node.density();
        let chain = node.modifier_chain();
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision();
        if let Some(inputs) = self.try_sync_cached(density, chain, at, revision) {
            return inputs;
        }
        let root = if node.is_window_root() {
            RootKind::Window
        } else {
            RootKind::Node
        };
        self.walk_and_cache(chain, root, density, at, revision)
    }

    pub(super) fn sync_subcompose(
        &mut self,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
    ) -> ModifierChainInputs {
        let at = PrepareAt {
            density: density.density(),
            direction: chain.layout_direction(),
        };
        let revision = chain.revision();
        if let Some(inputs) = self.try_sync_cached(density, chain, at, revision) {
            return inputs;
        }
        self.walk_and_cache(chain, RootKind::Node, density, at, revision)
    }

    #[inline]
    fn try_sync_cached(
        &mut self,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
        at: PrepareAt,
        revision: u64,
    ) -> Option<ModifierChainInputs> {
        // A walk reads every entry, so it takes the changes too.
        let changed = chain.take_changed_in_place();
        let synced = self.state.synced_inputs()?;
        if synced.revision == REVISION_OVERFLOW
            || u64::from(synced.revision) != revision
            || !crate::density::scale_matches(synced.scale_id, at.density)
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
        density: crate::density::Density,
        at: PrepareAt,
        revision: u64,
    ) -> ModifierChainInputs {
        let inputs = self.walk(chain, root, density, at);
        self.state.set_synced(revision, inputs);
        // Other modifiers may place other coordinators.
        self.state.set_flag(CHAIN_MOVED_BIT, true);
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
            self.state.set_flag(CHAIN_MOVED_BIT, true);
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
            self.state.set_flag(CHAIN_ALL_DIRECT_BIT, false);
            self.state.set_flag(CHAIN_HAS_OFFSET_BIT, false);
            return inputs;
        }

        let chain = chain_handle.chain();
        // The layout modifiers of the chain in order, with their entries,
        // which a rebuild reads again: a chain holds a few.
        let mut layouts: SmallVec<[(usize, Found<'_>); 8]> = SmallVec::new();
        if let Some(packed) = crate::modifier::packed_chain::packed_of_chain(chain) {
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
            self.state.set_flag(CHAIN_ALL_DIRECT_BIT, false);
            self.state.set_flag(CHAIN_HAS_OFFSET_BIT, false);
            return inputs;
        }
        if self.nodes.is_empty() || !self.nodes.takes_all(&layouts, at) {
            self.nodes.rebuild(&layouts, at);
        }
        self.state
            .set_flag(CHAIN_ALL_DIRECT_BIT, self.nodes.all_direct());
        self.state
            .set_flag(CHAIN_HAS_OFFSET_BIT, self.nodes.has_offset());
        inputs
    }

    // What the last measure through this chain holds for: the policy's own
    // range, then each layout modifier from the innermost out turns its
    // content's range into its own; any other node passes its constraints
    // through.
    pub(super) fn measured_hold(
        &self,
        density: f32,
        policy: &dyn MeasurePolicy,
        measurables: Measurables<'_>,
        trace: &ChainMeasureTrace,
        outer_size: Size,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        if let Some(words) = self.nodes.outer_direct_size_words() {
            let size_el = SizeElement::from_words(&words);
            if size_el.fixes_both_axes() {
                return cranpose_foundation::PlainLayout::measure_hold(
                    &size_el,
                    density,
                    trace.node(0),
                    outer_size,
                    cranpose_ui_layout::WrappedHold {
                        size: outer_size,
                        hold: None,
                    },
                );
            }
        }
        let inner_size = self.state.inner_size.get();
        let mut wrapped = cranpose_ui_layout::WrappedHold {
            size: inner_size,
            hold: trace
                .inner_constraints
                .and_then(|constraints| policy.measure_hold(measurables, constraints, inner_size)),
        };
        if let Some(source) = self.nodes.as_one_link() {
            let hold = source.measure_hold(density, trace.node(0), outer_size, wrapped);
            wrapped = cranpose_ui_layout::WrappedHold {
                size: outer_size,
                hold,
            };
        } else {
            match &self.nodes {
                CoordinatorNodes::TwoDirect(pair) => {
                    for index in (0..2).rev() {
                        let size = if index == 0 {
                            outer_size
                        } else {
                            pair.inner_measured_size().get()
                        };
                        let constraints = trace.node(index);
                        let (kind, words) = pair.unpack(index);
                        let hold = DirectPair::layout_fns(kind).measure_hold(
                            &words,
                            density,
                            constraints,
                            size,
                            wrapped,
                        );
                        wrapped = cranpose_ui_layout::WrappedHold { size, hold };
                    }
                }
                CoordinatorNodes::Many(nodes) => {
                    for (index, node) in nodes.iter().enumerate().rev() {
                        let size = if index == 0 {
                            outer_size
                        } else {
                            node.measured_size.get()
                        };
                        let hold = node.source.as_link().measure_hold(
                            density,
                            trace.node(index),
                            size,
                            wrapped,
                        );
                        wrapped = cranpose_ui_layout::WrappedHold { size, hold };
                    }
                }
                _ => {}
            }
        }
        wrapped.hold
    }

    // Whether the policy's last measure through this chain ignored its
    // children's sizes. The layout modifiers around it see only its size,
    // which then stays as it is.
    pub(super) fn ignores_child_sizes(
        &self,
        policy: &dyn MeasurePolicy,
        measurables: Measurables<'_>,
        trace: &ChainMeasureTrace,
    ) -> bool {
        trace
            .inner_constraints
            .is_some_and(|constraints| policy.ignores_child_sizes(measurables, constraints))
    }

    #[inline]
    pub(super) fn is_direct(&self) -> bool {
        self.state.flag(CHAIN_ALL_DIRECT_BIT)
    }

    pub(super) fn enter_direct(
        &self,
        mut constraints: Constraints,
        density: f32,
        trace: &mut ChainMeasureTrace,
    ) -> Constraints {
        match &self.nodes {
            CoordinatorNodes::Empty => constraints,
            CoordinatorNodes::OnePassThrough(_) => {
                trace.set_node(0, constraints);
                constraints
            }
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                trace.set_node(0, constraints);
                kind.direct_inner_constraints(words, constraints, density)
            }
            CoordinatorNodes::TwoDirect(pair) => {
                for index in 0..2 {
                    trace.set_node(index, constraints);
                    let (kind, words) = pair.unpack(index);
                    constraints = kind.direct_inner_constraints(&words, constraints, density);
                }
                constraints
            }
            CoordinatorNodes::Many(nodes) => {
                for (index, node) in nodes.iter().enumerate() {
                    trace.set_node(index, constraints);
                    if matches!(node.source, super::coordinator_node::Source::PassThrough(_)) {
                        continue;
                    }
                    constraints = node.direct_inner_constraints(constraints, density);
                }
                constraints
            }
            _ => {
                trace.set_node(0, constraints);
                constraints
            }
        }
    }

    pub(super) fn exit_direct(
        &self,
        mut inner_constraints: Constraints,
        mut size: Size,
        mut alignment_lines: AlignmentLines,
        trace: &mut ChainMeasureTrace,
    ) -> (Size, Point, AlignmentLines) {
        let mut moved = self.state.inner_size.replace(size) != size;
        trace.inner_constraints = Some(inner_constraints);
        let mut accumulated = Point::default();
        match &self.nodes {
            CoordinatorNodes::Empty => {}
            CoordinatorNodes::TwoDirect(pair) => {
                for index in (0..2).rev() {
                    let outer_constraints = trace.node(index);
                    let (kind, words) = pair.unpack(index);
                    apply_direct_step(
                        kind,
                        &words,
                        outer_constraints,
                        inner_constraints,
                        &mut size,
                        &mut accumulated,
                        &mut alignment_lines,
                    );
                    if index == 1 {
                        moved |= pair.inner_measured_size().replace(size) != size;
                    }
                    inner_constraints = outer_constraints;
                }
            }
            CoordinatorNodes::OneDirect { kind, words, .. } => {
                let outer_constraints = trace.node(0);
                apply_direct_step(
                    *kind,
                    words,
                    outer_constraints,
                    inner_constraints,
                    &mut size,
                    &mut accumulated,
                    &mut alignment_lines,
                );
            }
            CoordinatorNodes::Many(nodes) => {
                moved |= exit_direct_slice(
                    nodes,
                    &mut inner_constraints,
                    &mut size,
                    &mut accumulated,
                    &mut alignment_lines,
                    trace,
                );
            }
            _ => {}
        }
        if moved {
            self.state.set_flag(CHAIN_MOVED_BIT, true);
        }
        (size, accumulated, alignment_lines)
    }

    // Measures the chain under `constraints`, its coordinators from the
    // outermost in and then the leaf of `frame`.
    pub(super) fn measure(
        &self,
        frame: &CoordinatorFrame<'_>,
        constraints: Constraints,
    ) -> Placeable {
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

    // Notes that a measure placed the coordinators, and says whether one of
    // them moved since the last note.
    #[inline]
    pub(super) fn note_one_content_offset(&self, prev: Point, next: Point) {
        if self.nodes.is_one() && prev != next {
            self.state.set_flag(CHAIN_MOVED_BIT, true);
        }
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
        content_offset: Point,
    ) -> Option<GeometryRect> {
        let inputs = self
            .state
            .synced_inputs()
            .filter(|_| self.state.flag(CHAIN_PLACED_BIT))?;
        let trailing = usize::from(self.state.trailing_pass_through);
        if !inputs.uses_chain {
            return (ordinal <= trailing).then(|| GeometryRect::from_size(node_size));
        }
        let offset = if self.state.flag(CHAIN_HAS_OFFSET_BIT) {
            self.nodes.offset()
        } else {
            Point::default()
        };
        self.nodes.placed_rect(
            ordinal,
            (node_size, self.state.inner_size.get()),
            trailing,
            (offset, content_offset),
        )
    }
}

fn apply_direct_step(
    kind: DirectLayoutKind,
    words: &[u32; cranpose_foundation::PLAIN_WORDS_MAX],
    outer_constraints: Constraints,
    inner_constraints: Constraints,
    size: &mut Size,
    accumulated: &mut Point,
    alignment_lines: &mut AlignmentLines,
) {
    match kind {
        DirectLayoutKind::Padding => {
            let (outer_size, offset) =
                PaddingElement::from_words(words).place_size_prepared(outer_constraints, *size);
            *size = outer_size;
            accumulated.x += offset.x;
            accumulated.y += offset.y;
            if offset.y != 0.0 {
                *alignment_lines = alignment_lines.translated(offset.y);
            }
        }
        DirectLayoutKind::Fill => {
            *size = FillElement::from_words(words).place_size(
                outer_constraints,
                inner_constraints,
                *size,
            );
        }
        DirectLayoutKind::Size => {
            *size = SizeElement::from_words(words).place_size_prepared(inner_constraints, *size);
        }
        DirectLayoutKind::Offset => {
            let offset = OffsetElement::from_words(words).placed_prepared();
            accumulated.x += offset.x;
            accumulated.y += offset.y;
            if offset.y != 0.0 {
                *alignment_lines = alignment_lines.translated(offset.y);
            }
        }
        DirectLayoutKind::FractionalOffset => {
            let offset = FractionalOffsetElement::from_words(words).offset_for(*size);
            accumulated.x += offset.x;
            accumulated.y += offset.y;
            if offset.y != 0.0 {
                *alignment_lines = alignment_lines.translated(offset.y);
            }
        }
        DirectLayoutKind::PassThrough | DirectLayoutKind::Unsupported => {}
    }
}

fn exit_direct_slice(
    nodes: &[CoordinatorNode],
    inner_constraints: &mut Constraints,
    size: &mut Size,
    accumulated: &mut Point,
    alignment_lines: &mut AlignmentLines,
    trace: &ChainMeasureTrace,
) -> bool {
    let mut moved = false;
    for (index, node) in nodes.iter().enumerate().rev() {
        let super::coordinator_node::Source::Direct { kind, words, .. } = &node.source else {
            if index > 0 {
                moved |= node.measured_size.replace(*size) != *size;
            }
            moved |= node.accumulated_offset.replace(*accumulated) != *accumulated;
            continue;
        };
        let outer_constraints = trace.node(index);
        apply_direct_step(
            *kind,
            words,
            outer_constraints,
            *inner_constraints,
            size,
            accumulated,
            alignment_lines,
        );
        if index > 0 {
            moved |= node.measured_size.replace(*size) != *size;
        }
        moved |= node.accumulated_offset.replace(*accumulated) != *accumulated;
        *inner_constraints = outer_constraints;
    }
    moved
}
