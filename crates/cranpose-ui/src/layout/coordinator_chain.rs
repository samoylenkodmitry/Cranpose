// A layout node's chain of coordinators: its layout modifiers, each
// measuring the next and the last its measure policy, with the sizes and
// offsets each measure leaves on them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{NodeId, PackedU64};
use cranpose_foundation::{
    NodeCapabilities, PLAIN_WORDS_MAX, PlainElement, PlainIntrinsic, PlainLayoutFns, PrepareAt,
};
use cranpose_ui_layout::{AlignmentLines, Constraints, Measurables, MeasurePolicy, Placement};
use smallvec::SmallVec;

use super::{
    LayoutNodeContext, ModifierChainInputs,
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
    fn measure_leaf(&self, chain: &CoordinatorChain, constraints: Constraints) -> Placeable;
}

enum CoordinatorLeaf<'a> {
    Policy {
        measure_policy: &'a Rc<dyn MeasurePolicy>,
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
        measure_policy: &'a Rc<dyn MeasurePolicy>,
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

struct CoordinatorLink<'chain, 'frame_ref, 'frame_data> {
    chain: &'chain CoordinatorChain,
    frame: &'frame_ref CoordinatorFrame<'frame_data>,
    index: usize,
    alignment_lines: Cell<AlignmentLines>,
}

impl<'chain, 'frame_ref, 'frame_data> CoordinatorLink<'chain, 'frame_ref, 'frame_data> {
    fn new(
        chain: &'chain CoordinatorChain,
        frame: &'frame_ref CoordinatorFrame<'frame_data>,
        index: usize,
    ) -> Self {
        Self {
            chain,
            frame,
            index,
            alignment_lines: Cell::default(),
        }
    }
}

impl Measurable for CoordinatorLink<'_, '_, '_> {
    fn measure(&self, constraints: Constraints) -> Placeable {
        let placeable = self.chain.measure_from(self.index, self.frame, constraints);
        self.alignment_lines.set(placeable.alignment_lines());
        placeable
    }

    fn min_intrinsic_width(&self, height: f32) -> f32 {
        self.chain
            .intrinsic_from(self.index, self.frame, IntrinsicKind::MinWidth(height))
    }

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        self.chain
            .intrinsic_from(self.index, self.frame, IntrinsicKind::MaxWidth(height))
    }

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        self.chain
            .intrinsic_from(self.index, self.frame, IntrinsicKind::MinHeight(width))
    }

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        self.chain
            .intrinsic_from(self.index, self.frame, IntrinsicKind::MaxHeight(width))
    }
}

struct CoordinatorNode {
    source: Source,
    measured_size: Cell<Size>,
    accumulated_offset: Cell<Point>,
}

const _: () = assert!(
    size_of::<CoordinatorNode>() <= 48,
    "CoordinatorNode stays at most 48 B"
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectLayoutKind {
    Unsupported,
    PassThrough,
    Padding,
    Fill,
    Size,
    Offset,
    FractionalOffset,
}

// What a coordinator measures with. A measure runs while the applier is
// free for the children's measures, so the coordinator keeps what it needs
// of its modifier: the node, or a plain element's table and its words as
// the last sync read them, prepared for the sync's density and direction.
enum Source {
    Node {
        index: u16,
        node: Rc<RefCell<dyn cranpose_foundation::ModifierNode>>,
    },
    Plain {
        index: u16,
        kind: DirectLayoutKind,
        layout: &'static PlainLayoutFns,
        words: [u32; PLAIN_WORDS_MAX],
    },
    // A layout-capable modifier that measures nothing itself (e.g. clip,
    // scroll motion/translation context, weight).
    PassThrough(u16),
}

impl Source {
    fn modifier_index(&self) -> usize {
        match *self {
            Self::Node { index, .. } | Self::Plain { index, .. } | Self::PassThrough(index) => {
                usize::from(index)
            }
        }
    }
}

// The layout modifier at an entry of a chain, as a walk reads it.
enum Found<'a> {
    Node(&'a Rc<RefCell<dyn cranpose_foundation::ModifierNode>>),
    Plain(
        &'static PlainLayoutFns,
        DirectLayoutKind,
        &'a [u32; PLAIN_WORDS_MAX],
    ),
    PassThrough,
}

impl<'a> Found<'a> {
    fn at(
        chain: &'a cranpose_foundation::ModifierNodeChain,
        index: usize,
        node_ref: &cranpose_foundation::modifier::ModifierChainNodeRef<'_>,
    ) -> Option<Self> {
        match chain.get_node_rc(index) {
            Some(node) => {
                if node.borrow().as_layout_node().is_some() {
                    Some(Self::Node(node))
                } else {
                    Some(Self::PassThrough)
                }
            }
            None => chain
                .plain_layout(index)
                .map(|(layout, words)| match layout {
                    None => Self::PassThrough,
                    Some(layout) => {
                        let kind = if node_ref.plain::<PaddingElement>().is_some() {
                            DirectLayoutKind::Padding
                        } else if node_ref.plain::<FillElement>().is_some() {
                            DirectLayoutKind::Fill
                        } else if node_ref.plain::<SizeElement>().is_some() {
                            DirectLayoutKind::Size
                        } else if node_ref.plain::<OffsetElement>().is_some() {
                            DirectLayoutKind::Offset
                        } else if node_ref.plain::<FractionalOffsetElement>().is_some() {
                            DirectLayoutKind::FractionalOffset
                        } else {
                            DirectLayoutKind::Unsupported
                        };
                        Self::Plain(layout, kind, words)
                    }
                }),
        }
    }

    fn source(&self, index: usize, at: PrepareAt) -> Source {
        let index = u16::try_from(index).expect("modifier chain index fits u16");
        match *self {
            Self::Node(node) => Source::Node {
                index,
                node: Rc::clone(node),
            },
            Self::Plain(layout, kind, words) => Source::Plain {
                index,
                kind,
                layout,
                words: layout.prepare(words, at),
            },
            Self::PassThrough => Source::PassThrough(index),
        }
    }
}

impl CoordinatorNode {
    fn new(source: Source) -> Self {
        Self {
            source,
            measured_size: Cell::new(Size::default()),
            accumulated_offset: Cell::new(Point::default()),
        }
    }

    fn modifier_index(&self) -> usize {
        self.source.modifier_index()
    }

    fn direct_kind(&self) -> DirectLayoutKind {
        match self.source {
            Source::Node { .. } => DirectLayoutKind::Unsupported,
            Source::Plain { kind, .. } => kind,
            Source::PassThrough(_) => DirectLayoutKind::PassThrough,
        }
    }

    #[inline]
    fn direct_inner_constraints(&self, constraints: Constraints, density: f32) -> Constraints {
        let Source::Plain { kind, words, .. } = &self.source else {
            return constraints;
        };
        match kind {
            DirectLayoutKind::Padding => {
                PaddingElement::from_words(words).inner_constraints_prepared(constraints)
            }
            DirectLayoutKind::Fill => {
                FillElement::from_words(words).inner_constraints(constraints, density)
            }
            DirectLayoutKind::Size => {
                SizeElement::from_words(words).inner_constraints_prepared(constraints)
            }
            DirectLayoutKind::Offset
            | DirectLayoutKind::FractionalOffset
            | DirectLayoutKind::PassThrough
            | DirectLayoutKind::Unsupported => constraints,
        }
    }

    // Takes the words of the coordinator's plain element again from `chain`,
    // whose entries stand where the last walk found them.
    fn read_plain(&mut self, chain: &cranpose_foundation::ModifierNodeChain, at: PrepareAt) {
        if let Source::Plain {
            index,
            layout,
            words,
            ..
        } = &mut self.source
            && let Some((_, found)) = chain.plain_layout(usize::from(*index))
        {
            *words = layout.prepare(found, at);
        }
    }

    // Whether the coordinator stands for `found` at `modifier_index`: the
    // same node, or a plain element of the same measure, whose words it
    // then takes.
    fn takes(&mut self, modifier_index: usize, found: &Found<'_>, at: PrepareAt) -> bool {
        if self.modifier_index() != modifier_index {
            return false;
        }
        match (&mut self.source, found) {
            (Source::Node { node: held, .. }, Found::Node(node)) => Rc::ptr_eq(held, node),
            (
                Source::Plain {
                    layout,
                    kind,
                    words,
                    ..
                },
                Found::Plain(found_layout, found_kind, found_words),
            ) => {
                let same = *kind == *found_kind && std::ptr::eq(*layout, *found_layout);
                if same {
                    *words = layout.prepare(found_words, at);
                }
                same
            }
            (Source::PassThrough(_), Found::PassThrough) => true,
            _ => false,
        }
    }
}

// What a walk of a chain gave, with the chain revision it read: the inputs
// but the density, which the node holds, and the density's scale, which
// put the offsets on the device grid.
#[derive(Clone, Copy)]
struct SyncedInputs {
    revision: PackedU64,
    scale: f32,
    offset: Point,
    window_root: bool,
    uses_chain: bool,
}

impl SyncedInputs {
    fn of(revision: u64, inputs: ModifierChainInputs) -> Self {
        Self {
            revision: PackedU64::new(revision),
            scale: inputs.density.density(),
            offset: inputs.offset,
            window_root: inputs.window_root,
            uses_chain: inputs.uses_chain,
        }
    }

    fn inputs(self, density: crate::density::Density) -> ModifierChainInputs {
        ModifierChainInputs {
            density,
            window_root: self.window_root,
            offset: self.offset,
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

#[derive(Default)]
pub(super) struct CoordinatorChain {
    nodes: Vec<CoordinatorNode>,
    // The chain revision the nodes were last synced at and what the walk
    // gave: a node whose modifiers did not change since measures again
    // without walking its chain.
    synced: Option<SyncedInputs>,
    // The size the node's own measure policy measured its content at.
    inner_size: Cell<Size>,
    // Trailing pass-through layout-capable entries share the inner content
    // coordinator rect, so they need no per-frame coordinator node.
    trailing_pass_through: u16,
    flags: Cell<u8>,
}

const _: () = assert!(
    size_of::<CoordinatorChain>() <= 64,
    "CoordinatorChain stays at most 64 B"
);

impl CoordinatorChain {
    fn set_flag(&self, bit: u8, value: bool) {
        let current = self.flags.get();
        self.flags
            .set(if value { current | bit } else { current & !bit });
    }

    fn flag(&self, bit: u8) -> bool {
        (self.flags.get() & bit) != 0
    }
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
        let synced = self.synced?;
        if synced.revision.get() != revision || synced.scale.to_bits() != at.density.to_bits() {
            return None;
        }
        // Values changed in place: the entries stand where they were,
        // and the coordinators of those entries take their words again.
        if changed != 0 {
            self.read_changed(chain.chain(), changed, at);
        }
        Some(synced.inputs(density))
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
        self.synced = Some(SyncedInputs::of(revision, inputs));
        // Other modifiers may place other coordinators.
        self.set_flag(CHAIN_MOVED_BIT, true);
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
        for coordinator in &mut self.nodes {
            let index = u32::try_from(coordinator.modifier_index()).unwrap_or(u32::MAX);
            if changed.checked_shr(index).is_some_and(|rest| rest & 1 == 1) {
                coordinator.read_plain(chain, at);
            }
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
            self.trailing_pass_through = 0;
            self.set_flag(CHAIN_ALL_DIRECT_BIT, false);
            return inputs;
        }

        let chain = chain_handle.chain();
        // The layout modifiers of the chain in order, with their entries,
        // which a rebuild reads again: a chain holds a few.
        let mut layouts: SmallVec<[(usize, Found<'_>); 8]> = SmallVec::new();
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

        let mut trailing = 0_u16;
        while matches!(layouts.last(), Some((_, Found::PassThrough))) {
            layouts.pop();
            trailing = trailing.saturating_add(1);
        }
        self.trailing_pass_through = trailing;
        inputs.uses_chain = !layouts.is_empty();
        if !inputs.uses_chain {
            self.nodes.clear();
            self.set_flag(CHAIN_ALL_DIRECT_BIT, false);
            return inputs;
        }
        let matches = layouts.len() == self.nodes.len()
            && self
                .nodes
                .iter_mut()
                .zip(&layouts)
                .all(|(candidate, (index, found))| candidate.takes(*index, found, at));
        if !matches {
            self.rebuild(&layouts, at);
        }
        self.set_flag(
            CHAIN_ALL_DIRECT_BIT,
            self.nodes
                .iter()
                .all(|node| node.direct_kind() != DirectLayoutKind::Unsupported),
        );
        inputs
    }

    fn rebuild(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) {
        let mut previous_nodes: SmallVec<[CoordinatorNode; 8]> = SmallVec::new();
        while let Some(node) = self.nodes.pop() {
            previous_nodes.push(node);
        }
        if self.nodes.capacity() < layouts.len() {
            self.nodes.reserve_exact(layouts.len());
        }
        for (index, found) in layouts {
            match previous_nodes
                .iter_mut()
                .position(|candidate| candidate.takes(*index, found, at))
            {
                Some(position) => self.nodes.push(previous_nodes.swap_remove(position)),
                None => self
                    .nodes
                    .push(CoordinatorNode::new(found.source(*index, at))),
            }
        }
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
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        let inner_size = self.inner_size.get();
        let mut wrapped = cranpose_ui_layout::WrappedHold {
            size: inner_size,
            hold: trace
                .inner_constraints
                .and_then(|constraints| policy.measure_hold(measurables, constraints, inner_size)),
        };
        for (index, node) in self.nodes.iter().enumerate().rev() {
            let size = node.measured_size.get();
            let constraints = trace.node(index);
            let hold = match &node.source {
                Source::Node { node: held, .. } => match held.borrow().as_layout_node() {
                    Some(layout) => layout.measure_hold(density, constraints, size, wrapped),
                    None => wrapped.hold,
                },
                Source::Plain { layout, words, .. } => {
                    layout.measure_hold(words, density, constraints, size, wrapped)
                }
                Source::PassThrough(_) => wrapped.hold,
            };
            wrapped = cranpose_ui_layout::WrappedHold { size, hold };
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
        self.flag(CHAIN_ALL_DIRECT_BIT)
    }

    pub(super) fn enter_direct(
        &self,
        mut constraints: Constraints,
        density: f32,
        trace: &mut ChainMeasureTrace,
    ) -> Constraints {
        for (index, node) in self.nodes.iter().enumerate() {
            trace.set_node(index, constraints);
            if matches!(node.source, Source::PassThrough(_)) {
                continue;
            }
            constraints = node.direct_inner_constraints(constraints, density);
        }
        constraints
    }

    pub(super) fn exit_direct(
        &self,
        mut inner_constraints: Constraints,
        mut size: Size,
        mut alignment_lines: AlignmentLines,
        trace: &mut ChainMeasureTrace,
    ) -> (Size, Point, AlignmentLines) {
        let mut moved = self.inner_size.replace(size) != size;
        trace.inner_constraints = Some(inner_constraints);
        let mut accumulated = Point::default();
        for (index, node) in self.nodes.iter().enumerate().rev() {
            let Source::Plain { kind, words, .. } = &node.source else {
                moved |= node.measured_size.replace(size) != size;
                moved |= node.accumulated_offset.replace(accumulated) != accumulated;
                continue;
            };
            let outer_constraints = trace.node(index);
            match kind {
                DirectLayoutKind::Padding => {
                    let (outer_size, offset) = PaddingElement::from_words(words)
                        .place_size_prepared(outer_constraints, size);
                    size = outer_size;
                    accumulated.x += offset.x;
                    accumulated.y += offset.y;
                    if offset.y != 0.0 {
                        alignment_lines = alignment_lines.translated(offset.y);
                    }
                }
                DirectLayoutKind::Fill => {
                    size = FillElement::from_words(words).place_size(
                        outer_constraints,
                        inner_constraints,
                        size,
                    );
                }
                DirectLayoutKind::Size => {
                    size =
                        SizeElement::from_words(words).place_size_prepared(inner_constraints, size);
                }
                DirectLayoutKind::Offset => {
                    let offset = OffsetElement::from_words(words).placed_prepared();
                    accumulated.x += offset.x;
                    accumulated.y += offset.y;
                    if offset.y != 0.0 {
                        alignment_lines = alignment_lines.translated(offset.y);
                    }
                }
                DirectLayoutKind::FractionalOffset => {
                    let offset = FractionalOffsetElement::from_words(words).offset_for(size);
                    accumulated.x += offset.x;
                    accumulated.y += offset.y;
                    if offset.y != 0.0 {
                        alignment_lines = alignment_lines.translated(offset.y);
                    }
                }
                DirectLayoutKind::PassThrough | DirectLayoutKind::Unsupported => {}
            }
            moved |= node.measured_size.replace(size) != size;
            moved |= node.accumulated_offset.replace(accumulated) != accumulated;
            inner_constraints = outer_constraints;
        }
        if moved {
            self.set_flag(CHAIN_MOVED_BIT, true);
        }
        (size, accumulated, alignment_lines)
    }

    pub(super) fn record_leaf(&self, size: Size) {
        self.place(&self.inner_size, size);
    }

    #[inline]
    fn measure_leaf(&self, frame: &CoordinatorFrame<'_>, constraints: Constraints) -> Placeable {
        match &frame.leaf {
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
                self.record_leaf(measurement.size);
                if let Some(trace) = frame.trace {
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
            CoordinatorLeaf::Subcompose(leaf) => leaf.measure_leaf(self, constraints),
        }
    }

    pub(super) fn measure_from(
        &self,
        index: usize,
        frame: &CoordinatorFrame<'_>,
        constraints: Constraints,
    ) -> Placeable {
        let Some(node) = self.nodes.get(index) else {
            return self.measure_leaf(frame, constraints);
        };

        let wrapped = CoordinatorLink::new(self, frame, index + 1);
        if let Some(trace) = frame.trace {
            trace.borrow_mut().set_node(index, constraints);
        }
        let mut context = LayoutNodeContext::new(frame.density);
        let measured = match &node.source {
            Source::Node { node: held, .. } => held
                .borrow()
                .as_layout_node()
                .map(|layout| layout.measure(&mut context, &wrapped, constraints)),
            Source::Plain { layout, words, .. } => {
                Some(layout.measure(words, &mut context, &wrapped, constraints))
            }
            Source::PassThrough(_) => None,
        };
        let bits = context.invalidations();
        if bits != 0 {
            frame.invalidations.set(frame.invalidations.get() | bits);
        }
        // A modifier that measures nothing itself passes its content's
        // measure through.
        let Some(result) = measured else {
            let placeable = wrapped.measure(constraints);
            self.place(
                &node.measured_size,
                Size {
                    width: placeable.width(),
                    height: placeable.height(),
                },
            );
            let child_accumulated = self.total_content_offset_from(index + 1);
            self.place(&node.accumulated_offset, child_accumulated);
            return placeable;
        };

        self.place(&node.measured_size, result.size);
        let local_offset = Point {
            x: result.placement_offset_x,
            y: result.placement_offset_y,
        };
        let child_accumulated = self.total_content_offset_from(index + 1);
        let accumulated = Point {
            x: local_offset.x + child_accumulated.x,
            y: local_offset.y + child_accumulated.y,
        };
        self.place(&node.accumulated_offset, accumulated);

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

    pub(super) fn intrinsic_from(
        &self,
        index: usize,
        frame: &CoordinatorFrame<'_>,
        kind: IntrinsicKind,
    ) -> f32 {
        let Some(node) = self.nodes.get(index) else {
            return match &frame.leaf {
                CoordinatorLeaf::Policy {
                    measure_policy,
                    measurables,
                    ..
                } => policy_intrinsic(measure_policy.as_ref(), *measurables, kind),
                CoordinatorLeaf::Subcompose(_) => 0.0,
            };
        };
        let wrapped = CoordinatorLink::new(self, frame, index + 1);
        let density = frame.density;
        match &node.source {
            Source::Node { node: held, .. } => held.borrow().as_layout_node().map_or_else(
                || measurable_intrinsic(&wrapped, kind),
                |layout_node| layout_modifier_intrinsic(layout_node, &wrapped, kind, density),
            ),
            Source::Plain { layout, words, .. } => {
                layout.intrinsic(words, &wrapped, plain_intrinsic(kind), density)
            }
            Source::PassThrough(_) => measurable_intrinsic(&wrapped, kind),
        }
    }

    // Sets a size or an offset the coordinators' rects come from, noting a
    // coordinator that moved: a layer bounded by an inner coordinator
    // changes when that coordinator does, though the node's size may not.
    fn place<T: Copy + PartialEq>(&self, cell: &Cell<T>, value: T) {
        if cell.replace(value) != value {
            self.set_flag(CHAIN_MOVED_BIT, true);
        }
    }

    // Notes that a measure placed the coordinators, and says whether one of
    // them moved since the last note.
    pub(super) fn take_moved(&self) -> bool {
        let moved = self.flag(CHAIN_MOVED_BIT);
        self.flags
            .set((self.flags.get() | CHAIN_PLACED_BIT) & !CHAIN_MOVED_BIT);
        moved
    }

    // Where the last measure put the coordinator `ordinal`, relative to the
    // node drawn at its offset: for each layout modifier, from the outermost
    // in, where it was placed and its size, then the node's content. A node
    // of `node_size` without layout modifiers has its content alone, which
    // fills it. `None` before a measure placed them.
    pub(super) fn placed_rect(&self, ordinal: usize, node_size: Size) -> Option<GeometryRect> {
        let inputs = self.synced.filter(|_| self.flag(CHAIN_PLACED_BIT))?;
        let trailing = usize::from(self.trailing_pass_through);
        if !inputs.uses_chain {
            return (ordinal <= trailing).then(|| GeometryRect::from_size(node_size));
        }
        let content = self.total_content_offset_from(0);
        let placed = |inner_offset: Point, size: Size| GeometryRect {
            x: content.x - inner_offset.x - inputs.offset.x,
            y: content.y - inner_offset.y - inputs.offset.y,
            width: size.width,
            height: size.height,
        };
        match self.nodes.get(ordinal) {
            Some(node) => Some(placed(
                node.accumulated_offset.get(),
                node.measured_size.get(),
            )),
            None => (ordinal <= self.nodes.len() + trailing)
                .then(|| placed(Point::default(), self.inner_size.get())),
        }
    }

    fn total_content_offset_from(&self, index: usize) -> Point {
        self.nodes
            .get(index)
            .map_or_default(|node| node.accumulated_offset.get())
    }
}
