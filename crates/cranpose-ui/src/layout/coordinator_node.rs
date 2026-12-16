// One coordinator of a layout node's chain: a layout modifier of the chain,
// what it measures with and the size and offset its last measure left.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    slice,
};

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayoutFns, PrepareAt};
use cranpose_ui_layout::Constraints;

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
        match &mut self.source {
            Source::Direct { index, kind, words } => {
                if let Some(layout) = kind.plain_layout_fns()
                    && let Some((_, found)) = chain.plain_layout(usize::from(*index))
                {
                    *words = layout.prepare(&found, at);
                }
            }
            Source::PlainSmall { index, layout, .. } => {
                if let Some((_, found)) = chain.plain_layout(usize::from(*index)) {
                    self.source = Source::from_plain(*index, layout, layout.prepare(&found, at));
                }
            }
            Source::PlainLarge {
                index,
                layout,
                words,
            } => {
                if let Some((_, found)) = chain.plain_layout(usize::from(*index)) {
                    **words = layout.prepare(&found, at);
                }
            }
            Source::Node { .. } | Source::PassThrough(_) => {}
        }
    }

    // Whether the coordinator stands for `found` at `modifier_index`: the
    // same node, or a plain element of the same measure, whose words it
    // then takes.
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
        match (&mut self.source, found) {
            (Source::Node { node: held, .. }, Found::Node(node)) => Rc::ptr_eq(held, node),
            (
                Source::Direct { kind, words, .. },
                Found::Plain(found_layout, found_kind, found_words),
            ) => {
                let same = *kind == *found_kind;
                if same {
                    *words = found_layout.prepare(found_words, at);
                }
                same
            }
            (
                Source::PlainSmall { index, layout, .. },
                Found::Plain(found_layout, DirectLayoutKind::Unsupported, found_words),
            ) => {
                let same = std::ptr::eq(*layout, *found_layout);
                if same {
                    self.source =
                        Source::from_plain(*index, layout, layout.prepare(found_words, at));
                }
                same
            }
            (
                Source::PlainLarge { layout, words, .. },
                Found::Plain(found_layout, DirectLayoutKind::Unsupported, found_words),
            ) => {
                let same = std::ptr::eq(*layout, *found_layout);
                if same {
                    **words = layout.prepare(found_words, at);
                }
                same
            }
            (Source::PassThrough(_), Found::PassThrough) => true,
            _ => false,
        }
    }
}

// The coordinators of a chain, in its order. One coordinator or a compact
// pair of direct plain modifiers sits inline without a heap allocation.
#[derive(Default)]
pub(super) enum CoordinatorNodes {
    #[default]
    Empty,
    One(CoordinatorNode),
    TwoDirect(DirectPair),
    Many(Vec<CoordinatorNode>),
}

const _: () = assert!(
    size_of::<CoordinatorNodes>() <= 40,
    "CoordinatorNodes stays at most 40 B"
);

impl CoordinatorNodes {
    pub(super) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::One(_) | Self::TwoDirect(_) => *self = Self::Empty,
            Self::Many(nodes) => nodes.clear(),
        }
    }

    pub(super) fn all_direct(&self) -> bool {
        match self {
            Self::Empty | Self::TwoDirect(_) => true,
            Self::One(node) => node.direct_kind() != DirectLayoutKind::Unsupported,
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
            Self::One(node) => read_changed_slice(slice::from_mut(node), chain, changed, at),
            Self::TwoDirect(pair) => {
                if !pair.try_read_changed(chain, changed, at) {
                    let mut nodes = pair.materialize_nodes().into_iter().collect::<Vec<_>>();
                    read_changed_slice(&mut nodes, chain, changed, at);
                    *self = Self::Many(nodes);
                }
            }
            Self::Many(nodes) => read_changed_slice(nodes, chain, changed, at),
        }
    }

    pub(super) fn takes_all(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) -> bool {
        match (self, layouts) {
            (Self::Empty, []) => true,
            (Self::One(node), [(index, found)]) => node.takes(*index, found, at),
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

    pub(super) fn with_slice<R>(&self, f: impl FnOnce(&[CoordinatorNode]) -> R) -> R {
        match self {
            Self::Empty => f(&[]),
            Self::One(node) => f(slice::from_ref(node)),
            Self::TwoDirect(pair) => {
                let nodes = pair.materialize_nodes();
                let result = f(&nodes);
                pair.sync_measured_from(&nodes);
                result
            }
            Self::Many(nodes) => f(nodes),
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
                Self::One(mut node) => node.takes(*index, found, at).then_some(node),
                Self::TwoDirect(pair) => pair
                    .materialize_nodes()
                    .into_iter()
                    .find_map(|mut node| node.takes(*index, found, at).then_some(node)),
                Self::Many(nodes) => nodes
                    .into_iter()
                    .find_map(|mut node| node.takes(*index, found, at).then_some(node)),
            };
            *self =
                Self::One(taken.unwrap_or_else(|| CoordinatorNode::new(found.source(*index, at))));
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
            Self::One(node) => {
                let mut list = Vec::with_capacity(layouts.len());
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
