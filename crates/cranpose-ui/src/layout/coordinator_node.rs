// One coordinator of a layout node's chain: a layout modifier of the chain,
// what it measures with and the size and offset its last measure left.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayoutFns, PrepareAt};
use cranpose_ui_layout::Constraints;
use smallvec::SmallVec;

#[path = "direct_pair.rs"]
mod direct_pair;
pub(super) use direct_pair::DirectPair;

use crate::{
    modifier::{Point, Size},
    modifier_nodes::{
        FillElement, FractionalOffsetElement, OffsetElement, PaddingElement, SizeElement,
    },
};

pub(super) struct CoordinatorNode {
    pub(super) source: Source,
    pub(super) measured_size: Cell<Size>,
    pub(super) accumulated_offset: Cell<Point>,
}

const _: () = assert!(
    size_of::<CoordinatorNode>() <= 40,
    "CoordinatorNode stays at most 40 B"
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectLayoutKind {
    Unsupported,
    PassThrough,
    Padding,
    Fill,
    Size,
    Offset,
    FractionalOffset,
}

impl DirectLayoutKind {
    #[inline]
    pub(super) fn plain_layout_fns(self) -> Option<&'static PlainLayoutFns> {
        static PADDING_FNS: PlainLayoutFns = PlainLayoutFns::of::<PaddingElement>();
        static FILL_FNS: PlainLayoutFns = PlainLayoutFns::of::<FillElement>();
        static SIZE_FNS: PlainLayoutFns = PlainLayoutFns::of::<SizeElement>();
        static OFFSET_FNS: PlainLayoutFns = PlainLayoutFns::of::<OffsetElement>();
        static FRACTIONAL_OFFSET_FNS: PlainLayoutFns =
            PlainLayoutFns::of::<FractionalOffsetElement>();
        match self {
            Self::Padding => Some(&PADDING_FNS),
            Self::Fill => Some(&FILL_FNS),
            Self::Size => Some(&SIZE_FNS),
            Self::Offset => Some(&OFFSET_FNS),
            Self::FractionalOffset => Some(&FRACTIONAL_OFFSET_FNS),
            Self::PassThrough | Self::Unsupported => None,
        }
    }

    #[inline]
    pub(super) fn direct_inner_constraints(
        self,
        words: &[u32; PLAIN_WORDS_MAX],
        constraints: Constraints,
        density: f32,
    ) -> Constraints {
        match self {
            Self::Padding => {
                PaddingElement::from_words(words).inner_constraints_prepared(constraints)
            }
            Self::Fill => FillElement::from_words(words).inner_constraints(constraints, density),
            Self::Size => SizeElement::from_words(words).inner_constraints_prepared(constraints),
            Self::Offset | Self::FractionalOffset | Self::PassThrough | Self::Unsupported => {
                constraints
            }
        }
    }
}

// What a coordinator measures with. A measure runs while the applier is
// free for the children's measures, so the coordinator keeps what it needs
// of its modifier: the node, or a plain element's table and its words as
// the last sync read them, prepared for the sync's density and direction.
pub(super) enum Source {
    Node {
        index: u16,
        node: Rc<RefCell<dyn cranpose_foundation::ModifierNode>>,
    },
    Direct {
        index: u16,
        kind: DirectLayoutKind,
        words: [u32; PLAIN_WORDS_MAX],
    },
    // Non-direct plain layout elements (e.g. `IntrinsicSizeElement`) whose
    // words fit inline in two words.
    PlainSmall {
        index: u16,
        layout: &'static PlainLayoutFns,
        words: [u32; 2],
    },
    PlainLarge {
        index: u16,
        layout: &'static PlainLayoutFns,
        words: Box<[u32; PLAIN_WORDS_MAX]>,
    },
    // A layout-capable modifier that measures nothing itself (e.g. clip,
    // scroll motion/translation context, weight).
    PassThrough(u16),
}

const _: () = assert!(size_of::<Source>() <= 24, "Source stays at most 24 B");

impl Source {
    fn from_plain(
        index: u16,
        layout: &'static PlainLayoutFns,
        prepared: [u32; PLAIN_WORDS_MAX],
    ) -> Self {
        if prepared[2] == 0 && prepared[3] == 0 && prepared[4] == 0 {
            Self::PlainSmall {
                index,
                layout,
                words: [prepared[0], prepared[1]],
            }
        } else {
            Self::PlainLarge {
                index,
                layout,
                words: Box::new(prepared),
            }
        }
    }

    pub(super) fn modifier_index(&self) -> usize {
        match *self {
            Self::Node { index, .. }
            | Self::Direct { index, .. }
            | Self::PlainSmall { index, .. }
            | Self::PlainLarge { index, .. }
            | Self::PassThrough(index) => usize::from(index),
        }
    }

    pub(super) fn plain_layout_and_words(
        &self,
    ) -> Option<(&'static PlainLayoutFns, [u32; PLAIN_WORDS_MAX])> {
        match self {
            Self::Direct { kind, words, .. } => Some((kind.plain_layout_fns()?, *words)),
            Self::PlainSmall { layout, words, .. } => {
                Some((*layout, [words[0], words[1], 0, 0, 0]))
            }
            Self::PlainLarge { layout, words, .. } => Some((*layout, **words)),
            Self::Node { .. } | Self::PassThrough(_) => None,
        }
    }

    pub(super) fn direct_kind(&self) -> DirectLayoutKind {
        match self {
            Self::Node { .. } | Self::PlainSmall { .. } | Self::PlainLarge { .. } => {
                DirectLayoutKind::Unsupported
            }
            Self::Direct { kind, .. } => *kind,
            Self::PassThrough(_) => DirectLayoutKind::PassThrough,
        }
    }

    #[inline]
    pub(super) fn direct_inner_constraints(
        &self,
        constraints: Constraints,
        density: f32,
    ) -> Constraints {
        let Self::Direct { kind, words, .. } = self else {
            return constraints;
        };
        kind.direct_inner_constraints(words, constraints, density)
    }

    pub(super) fn read_plain(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        at: PrepareAt,
    ) {
        match self {
            Self::Direct { index, kind, words } => {
                if let Some(layout) = kind.plain_layout_fns()
                    && let Some((_, found)) = chain.plain_layout(usize::from(*index))
                {
                    *words = layout.prepare(&found, at);
                }
            }
            Self::PlainSmall { index, layout, .. } => {
                if let Some((_, found)) = chain.plain_layout(usize::from(*index)) {
                    *self = Self::from_plain(*index, layout, layout.prepare(&found, at));
                }
            }
            Self::PlainLarge {
                index,
                layout,
                words,
            } => {
                if let Some((_, found)) = chain.plain_layout(usize::from(*index)) {
                    **words = layout.prepare(&found, at);
                }
            }
            Self::Node { .. } | Self::PassThrough(_) => {}
        }
    }

    #[inline(never)]
    pub(super) fn takes(
        &mut self,
        modifier_index: usize,
        found: &Found<'_>,
        at: PrepareAt,
    ) -> bool {
        if self.modifier_index() != modifier_index {
            return false;
        }
        match (self, found) {
            (Self::Node { node: held, .. }, Found::Node(node)) => Rc::ptr_eq(held, node),
            (
                Self::Direct { kind, words, .. },
                Found::Plain(found_layout, found_kind, found_words),
            ) => {
                let same = *kind == *found_kind;
                if same {
                    *words = found_layout.prepare(found_words, at);
                }
                same
            }
            (
                slot @ Self::PlainSmall { .. },
                Found::Plain(found_layout, DirectLayoutKind::Unsupported, found_words),
            ) => {
                let Self::PlainSmall { index, layout, .. } = *slot else {
                    return false;
                };
                let same = std::ptr::eq(layout, *found_layout);
                if same {
                    *slot = Self::from_plain(index, layout, layout.prepare(found_words, at));
                }
                same
            }
            (
                Self::PlainLarge { layout, words, .. },
                Found::Plain(found_layout, DirectLayoutKind::Unsupported, found_words),
            ) => {
                let same = std::ptr::eq(*layout, *found_layout);
                if same {
                    **words = layout.prepare(found_words, at);
                }
                same
            }
            (Self::PassThrough(_), Found::PassThrough) => true,
            _ => false,
        }
    }

    #[inline]
    pub(super) fn prepared_offset(&self) -> Point {
        match self {
            Self::Direct {
                kind: DirectLayoutKind::Offset,
                words,
                ..
            } => OffsetElement::from_words(words).placed_prepared(),
            _ => Point::default(),
        }
    }
}

// The layout modifier at an entry of a chain, as a walk reads it.
pub(super) enum Found<'a> {
    Node(&'a Rc<RefCell<dyn cranpose_foundation::ModifierNode>>),
    Plain(
        &'static PlainLayoutFns,
        DirectLayoutKind,
        [u32; PLAIN_WORDS_MAX],
    ),
    PassThrough,
}

impl<'a> Found<'a> {
    pub(super) fn at(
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
                        let kind = node_ref.plain_words().map_or(
                            DirectLayoutKind::Unsupported,
                            |(fns, words)| {
                                let words = words.as_slice();
                                if fns.read::<PaddingElement>(words).is_some() {
                                    DirectLayoutKind::Padding
                                } else if fns.read::<FillElement>(words).is_some() {
                                    DirectLayoutKind::Fill
                                } else if fns.read::<SizeElement>(words).is_some() {
                                    DirectLayoutKind::Size
                                } else if fns.read::<OffsetElement>(words).is_some() {
                                    DirectLayoutKind::Offset
                                } else if fns.read::<FractionalOffsetElement>(words).is_some() {
                                    DirectLayoutKind::FractionalOffset
                                } else {
                                    DirectLayoutKind::Unsupported
                                }
                            },
                        );
                        Self::Plain(layout, kind, words)
                    }
                }),
        }
    }

    pub(super) fn source(&self, index: usize, at: PrepareAt) -> Source {
        let index = u16::try_from(index).expect("modifier chain index fits u16");
        match *self {
            Self::Node(node) => Source::Node {
                index,
                node: Rc::clone(node),
            },
            Self::Plain(layout, kind, words) => {
                let prepared = layout.prepare(&words, at);
                if kind.plain_layout_fns().is_some() {
                    Source::Direct {
                        index,
                        kind,
                        words: prepared,
                    }
                } else if prepared[2] == 0 && prepared[3] == 0 && prepared[4] == 0 {
                    Source::PlainSmall {
                        index,
                        layout,
                        words: [prepared[0], prepared[1]],
                    }
                } else {
                    Source::PlainLarge {
                        index,
                        layout,
                        words: Box::new(prepared),
                    }
                }
            }
            Self::PassThrough => Source::PassThrough(index),
        }
    }
}

impl CoordinatorNode {
    pub(super) fn new(source: Source) -> Self {
        Self {
            source,
            measured_size: Cell::new(Size::default()),
            accumulated_offset: Cell::new(Point::default()),
        }
    }

    pub(super) fn modifier_index(&self) -> usize {
        self.source.modifier_index()
    }

    pub(super) fn direct_kind(&self) -> DirectLayoutKind {
        match self.source {
            Source::Node { .. } | Source::PlainSmall { .. } | Source::PlainLarge { .. } => {
                DirectLayoutKind::Unsupported
            }
            Source::Direct { kind, .. } => kind,
            Source::PassThrough(_) => DirectLayoutKind::PassThrough,
        }
    }

    #[inline]
    pub(super) fn direct_inner_constraints(
        &self,
        constraints: Constraints,
        density: f32,
    ) -> Constraints {
        let Source::Direct { kind, words, .. } = &self.source else {
            return constraints;
        };
        kind.direct_inner_constraints(words, constraints, density)
    }

    // Takes the words of the coordinator's plain element again from `chain`,
    // whose entries stand where the last walk found them.
    pub(super) fn read_plain(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        at: PrepareAt,
    ) {
        self.source.read_plain(chain, at);
    }

    // Whether the coordinator stands for `found` at `modifier_index`: the
    // same node, or a plain element of the same measure, whose words it
    // then takes.
    pub(super) fn takes(
        &mut self,
        modifier_index: usize,
        found: &Found<'_>,
        at: PrepareAt,
    ) -> bool {
        self.source.takes(modifier_index, found, at)
    }
}

#[derive(Clone, Copy)]
pub(super) struct LinkNodeRef<'a> {
    pub(super) source: &'a Source,
    pub(super) measured_size: Option<&'a Cell<Size>>,
    pub(super) accumulated_offset: &'a Cell<Point>,
}

#[derive(Clone, Copy)]
pub(super) enum LinkNodes<'a> {
    One {
        source: &'a Source,
        accumulated_offset: &'a Cell<Point>,
    },
    Slice(&'a [CoordinatorNode]),
}

impl<'a> LinkNodes<'a> {
    #[inline]
    pub(super) fn get(self, index: usize) -> Option<LinkNodeRef<'a>> {
        match self {
            Self::One {
                source,
                accumulated_offset,
            } => (index == 0).then_some(LinkNodeRef {
                source,
                measured_size: None,
                accumulated_offset,
            }),
            Self::Slice(nodes) => nodes.get(index).map(|node| LinkNodeRef {
                source: &node.source,
                measured_size: (index > 0).then_some(&node.measured_size),
                accumulated_offset: &node.accumulated_offset,
            }),
        }
    }

    #[inline]
    pub(super) fn content_offset_from(self, index: usize) -> Point {
        match self {
            Self::One {
                accumulated_offset, ..
            } => {
                if index == 0 {
                    accumulated_offset.get()
                } else {
                    Point::default()
                }
            }
            Self::Slice(nodes) => nodes
                .get(index)
                .map_or_default(|node| node.accumulated_offset.get()),
        }
    }
}

// The coordinators of a chain, in its order. One coordinator (without
// duplicating the node's outer size) or a compact pair of direct plain
// modifiers sits inline in 32 B without a heap allocation.
#[derive(Default)]
pub(super) enum CoordinatorNodes {
    #[default]
    Empty,
    One {
        source: Source,
        accumulated_offset: Cell<Point>,
    },
    TwoDirect(DirectPair),
    Many(Vec<CoordinatorNode>),
}

const _: () = assert!(
    size_of::<CoordinatorNodes>() <= 32,
    "CoordinatorNodes stays at most 32 B"
);

impl CoordinatorNodes {
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::One { .. } | Self::TwoDirect(_) => *self = Self::Empty,
            Self::Many(nodes) => nodes.clear(),
        }
    }

    pub(super) fn has_offset(&self) -> bool {
        match self {
            Self::Empty | Self::TwoDirect(_) => false,
            Self::One { source, .. } => {
                matches!(
                    source,
                    Source::Direct {
                        kind: DirectLayoutKind::Offset,
                        ..
                    }
                )
            }
            Self::Many(nodes) => nodes.iter().any(|node| {
                matches!(
                    node.source,
                    Source::Direct {
                        kind: DirectLayoutKind::Offset,
                        ..
                    }
                )
            }),
        }
    }

    #[inline]
    pub(super) fn offset(&self) -> Point {
        match self {
            Self::Empty | Self::TwoDirect(_) => Point::default(),
            Self::One { source, .. } => source.prepared_offset(),
            Self::Many(nodes) => {
                let mut total = Point::default();
                for node in nodes {
                    let delta = node.source.prepared_offset();
                    total.x += delta.x;
                    total.y += delta.y;
                }
                total
            }
        }
    }

    pub(super) fn all_direct(&self) -> bool {
        match self {
            Self::Empty | Self::TwoDirect(_) => true,
            Self::One { source, .. } => source.direct_kind() != DirectLayoutKind::Unsupported,
            Self::Many(nodes) => nodes
                .iter()
                .all(|node| node.direct_kind() != DirectLayoutKind::Unsupported),
        }
    }

    pub(super) fn read_changed(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        changed: u64,
        at: PrepareAt,
    ) {
        match self {
            Self::Empty => {}
            Self::One { source, .. } => {
                let index = u32::try_from(source.modifier_index()).unwrap_or(u32::MAX);
                if changed.checked_shr(index).is_some_and(|rest| rest & 1 == 1) {
                    source.read_plain(chain, at);
                }
            }
            Self::TwoDirect(pair) => {
                if !pair.try_read_changed(chain, changed, at) {
                    let mut nodes = pair.materialize_nodes().into_iter().collect::<Vec<_>>();
                    read_changed_slice(&mut nodes, chain, changed, at);
                    *self = Self::Many(nodes);
                }
            }
            Self::Many(nodes) => {
                read_changed_slice(nodes, chain, changed, at);
            }
        }
    }

    pub(super) fn takes_all(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) -> bool {
        match (self, layouts) {
            (Self::Empty, []) => true,
            (Self::One { source, .. }, [(index, found)]) => source.takes(*index, found, at),
            (Self::TwoDirect(pair), [(index0, found0), (index1, found1)]) => {
                pair.takes((*index0, found0), (*index1, found1), at)
            }
            (Self::Many(nodes), layouts) if nodes.len() == layouts.len() => nodes
                .iter_mut()
                .zip(layouts)
                .all(|(candidate, (index, found))| candidate.takes(*index, found, at)),
            _ => false,
        }
    }

    pub(super) fn with_link<R>(&self, f: impl FnOnce(LinkNodes<'_>) -> R) -> R {
        match self {
            Self::Empty => f(LinkNodes::Slice(&[])),
            Self::One {
                source,
                accumulated_offset,
            } => f(LinkNodes::One {
                source,
                accumulated_offset,
            }),
            Self::TwoDirect(pair) => {
                let nodes = pair.materialize_nodes();
                let result = f(LinkNodes::Slice(&nodes));
                pair.sync_measured_from(&nodes);
                result
            }
            Self::Many(nodes) => f(LinkNodes::Slice(nodes)),
        }
    }

    // Makes the coordinators of `layouts`, in their order: each takes the
    // old coordinator that stands for it, or a new one. A list is sorted in
    // place: the coordinators before `position` are the new ones.
    #[inline(never)]
    pub(super) fn rebuild(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) {
        let previous = std::mem::take(self);
        if layouts.is_empty() {
            *self = Self::Empty;
            return;
        }
        if let [(index, found)] = layouts {
            let taken = match previous {
                Self::Empty => None,
                Self::One {
                    mut source,
                    accumulated_offset,
                } => source
                    .takes(*index, found, at)
                    .then_some((source, accumulated_offset)),
                Self::TwoDirect(pair) => {
                    pair.materialize_nodes().into_iter().find_map(|mut node| {
                        node.takes(*index, found, at)
                            .then_some((node.source, node.accumulated_offset))
                    })
                }
                Self::Many(nodes) => nodes.into_iter().find_map(|mut node| {
                    node.takes(*index, found, at)
                        .then_some((node.source, node.accumulated_offset))
                }),
            };
            let (source, accumulated_offset) =
                taken.unwrap_or_else(|| (found.source(*index, at), Cell::new(Point::default())));
            *self = Self::One {
                source,
                accumulated_offset,
            };
            return;
        }
        if let [(index0, found0), (index1, found1)] = layouts
            && let Some(pair) =
                DirectPair::try_from_layouts((*index0, found0), (*index1, found1), at)
        {
            *self = Self::TwoDirect(pair);
            return;
        }
        let mut list = match previous {
            Self::Empty => Vec::with_capacity(layouts.len()),
            Self::One {
                source,
                accumulated_offset,
            } => {
                let mut list = Vec::with_capacity(layouts.len());
                let node = CoordinatorNode::new(source);
                node.accumulated_offset.set(accumulated_offset.get());
                list.push(node);
                list
            }
            Self::TwoDirect(pair) => {
                let mut list = Vec::with_capacity(layouts.len());
                list.extend(pair.materialize_nodes());
                list
            }
            Self::Many(mut nodes) => {
                nodes.reserve_exact(layouts.len().saturating_sub(nodes.len()));
                nodes
            }
        };
        for (position, (index, found)) in layouts.iter().enumerate() {
            match list[position..]
                .iter_mut()
                .position(|node| node.takes(*index, found, at))
            {
                Some(offset) => list.swap(position, position + offset),
                None => list.insert(position, CoordinatorNode::new(found.source(*index, at))),
            }
        }
        list.truncate(layouts.len());
        *self = Self::Many(list);
    }

    pub(super) fn placed_rect(
        &self,
        ordinal: usize,
        node_size: Size,
        inner_size: Size,
        trailing: usize,
        offset: Point,
    ) -> Option<crate::modifier::Rect> {
        let (content, inner_offset, size) = match self {
            Self::Empty => {
                return (ordinal <= trailing).then(|| crate::modifier::Rect::from_size(node_size));
            }
            Self::One {
                accumulated_offset, ..
            } => {
                let content = accumulated_offset.get();
                match ordinal {
                    0 => (content, content, node_size),
                    _ if ordinal <= 1 + trailing => (content, Point::default(), inner_size),
                    _ => return None,
                }
            }
            Self::TwoDirect(pair) => {
                let content = pair.accumulated_offset(0);
                match ordinal {
                    0 => (content, content, node_size),
                    1 => (
                        content,
                        pair.accumulated_offset(1),
                        pair.inner_measured_size().get(),
                    ),
                    _ if ordinal <= 2 + trailing => (content, Point::default(), inner_size),
                    _ => return None,
                }
            }
            Self::Many(nodes) => placed_many_slot(nodes, ordinal, node_size, inner_size, trailing)?,
        };
        Some(crate::modifier::Rect {
            x: content.x - inner_offset.x - offset.x,
            y: content.y - inner_offset.y - offset.y,
            width: size.width,
            height: size.height,
        })
    }
}

fn placed_many_slot(
    nodes: &[CoordinatorNode],
    ordinal: usize,
    node_size: Size,
    inner_size: Size,
    trailing: usize,
) -> Option<(Point, Point, Size)> {
    let content = nodes
        .first()
        .map_or_default(|node| node.accumulated_offset.get());
    match nodes.get(ordinal) {
        Some(node) => Some((
            content,
            node.accumulated_offset.get(),
            if ordinal == 0 {
                node_size
            } else {
                node.measured_size.get()
            },
        )),
        None => {
            (ordinal <= nodes.len() + trailing).then_some((content, Point::default(), inner_size))
        }
    }
}

fn read_changed_slice(
    nodes: &mut [CoordinatorNode],
    chain: &cranpose_foundation::ModifierNodeChain,
    changed: u64,
    at: PrepareAt,
) {
    for coordinator in nodes {
        let index = u32::try_from(coordinator.modifier_index()).unwrap_or(u32::MAX);
        if changed.checked_shr(index).is_some_and(|rest| rest & 1 == 1) {
            coordinator.read_plain(chain, at);
        }
    }
}

pub(super) fn collect_packed_layouts(
    packed: crate::modifier::packed::Packed,
    at: PrepareAt,
    layouts: &mut SmallVec<[(usize, Found<'_>); 8]>,
    offset_total: &mut Point,
) {
    packed.for_each_layout_op(|index, op| {
        let kind = match &op {
            crate::modifier::packed::PackedOp::Padding(_) => DirectLayoutKind::Padding,
            crate::modifier::packed::PackedOp::Fill(_) => DirectLayoutKind::Fill,
            crate::modifier::packed::PackedOp::Size(_) => DirectLayoutKind::Size,
            crate::modifier::packed::PackedOp::Offset(offset) => {
                let delta = offset.placed(at);
                offset_total.x += delta.x;
                offset_total.y += delta.y;
                DirectLayoutKind::Offset
            }
            crate::modifier::packed::PackedOp::FractionalOffset(_) => {
                DirectLayoutKind::FractionalOffset
            }
            crate::modifier::packed::PackedOp::Intrinsic(_) => DirectLayoutKind::Unsupported,
            _ => return,
        };
        let (fns, words) = op.encode_plain();
        let found = match fns.layout() {
            Some(layout) => Found::Plain(layout, kind, words),
            None => Found::PassThrough,
        };
        layouts.push((index, found));
    });
}

pub(super) fn source_measure_hold(
    source: &Source,
    density: f32,
    constraints: Constraints,
    size: Size,
    wrapped: cranpose_ui_layout::WrappedHold,
) -> Option<cranpose_ui_layout::ConstraintsHold> {
    match source {
        Source::Node { node: held, .. } => match held.borrow().as_layout_node() {
            Some(layout) => layout.measure_hold(density, constraints, size, wrapped),
            None => wrapped.hold,
        },
        Source::PassThrough(_) => wrapped.hold,
        _ => source
            .plain_layout_and_words()
            .map_or(wrapped.hold, |(layout, words)| {
                layout.measure_hold(&words, density, constraints, size, wrapped)
            }),
    }
}
