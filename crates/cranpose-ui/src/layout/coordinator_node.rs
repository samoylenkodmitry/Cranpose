// One coordinator of a layout node's chain: a layout modifier of the chain,
// what it measures with and the size and offset its last measure left.

use std::{
    cell::{Cell, RefCell},
    ops::{Deref, DerefMut},
    rc::Rc,
    slice,
};

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayoutFns, PrepareAt};
use cranpose_ui_layout::Constraints;
use smallvec::SmallVec;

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
    size_of::<CoordinatorNode>() <= 48,
    "CoordinatorNode stays at most 48 B"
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

// What a coordinator measures with. A measure runs while the applier is
// free for the children's measures, so the coordinator keeps what it needs
// of its modifier: the node, or a plain element's table and its words as
// the last sync read them, prepared for the sync's density and direction.
pub(super) enum Source {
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
    pub(super) fn modifier_index(&self) -> usize {
        match *self {
            Self::Node { index, .. } | Self::Plain { index, .. } | Self::PassThrough(index) => {
                usize::from(index)
            }
        }
    }
}

// The layout modifier at an entry of a chain, as a walk reads it.
pub(super) enum Found<'a> {
    Node(&'a Rc<RefCell<dyn cranpose_foundation::ModifierNode>>),
    Plain(
        &'static PlainLayoutFns,
        DirectLayoutKind,
        &'a [u32; PLAIN_WORDS_MAX],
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

    pub(super) fn source(&self, index: usize, at: PrepareAt) -> Source {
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
            Source::Node { .. } => DirectLayoutKind::Unsupported,
            Source::Plain { kind, .. } => kind,
            Source::PassThrough(_) => DirectLayoutKind::PassThrough,
        }
    }

    #[inline]
    pub(super) fn direct_inner_constraints(
        &self,
        constraints: Constraints,
        density: f32,
    ) -> Constraints {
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
    pub(super) fn read_plain(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        at: PrepareAt,
    ) {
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

// The coordinators of a chain, in its order. Most chains hold one, which
// sits inline and takes no block of its own.
pub(super) enum CoordinatorNodes {
    One(CoordinatorNode),
    Many(Vec<CoordinatorNode>),
}

const _: () = assert!(
    size_of::<CoordinatorNodes>() <= 48,
    "CoordinatorNodes stays at most 48 B"
);

impl Default for CoordinatorNodes {
    fn default() -> Self {
        Self::Many(Vec::new())
    }
}

impl Deref for CoordinatorNodes {
    type Target = [CoordinatorNode];

    #[inline]
    fn deref(&self) -> &[CoordinatorNode] {
        match self {
            Self::One(node) => slice::from_ref(node),
            Self::Many(nodes) => nodes,
        }
    }
}

impl DerefMut for CoordinatorNodes {
    #[inline]
    fn deref_mut(&mut self) -> &mut [CoordinatorNode] {
        match self {
            Self::One(node) => slice::from_mut(node),
            Self::Many(nodes) => nodes,
        }
    }
}

impl CoordinatorNodes {
    pub(super) fn clear(&mut self) {
        match self {
            Self::One(_) => *self = Self::default(),
            Self::Many(nodes) => nodes.clear(),
        }
    }

    // Makes the coordinators of `layouts`, in their order: each takes the
    // old coordinator that stands for it, or a new one.
    pub(super) fn rebuild(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) {
        let mut previous_nodes: SmallVec<[CoordinatorNode; 8]> = SmallVec::new();
        let mut list = match std::mem::take(self) {
            Self::One(node) => {
                previous_nodes.push(node);
                Vec::new()
            }
            Self::Many(mut nodes) => {
                while let Some(node) = nodes.pop() {
                    previous_nodes.push(node);
                }
                nodes
            }
        };
        let mut next = |(index, found): &(usize, Found<'_>)| match previous_nodes
            .iter_mut()
            .position(|candidate| candidate.takes(*index, found, at))
        {
            Some(position) => previous_nodes.swap_remove(position),
            None => CoordinatorNode::new(found.source(*index, at)),
        };
        *self = match layouts {
            [only] => Self::One(next(only)),
            _ => {
                if list.capacity() < layouts.len() {
                    list.reserve_exact(layouts.len());
                }
                list.extend(layouts.iter().map(next));
                Self::Many(list)
            }
        };
    }
}
