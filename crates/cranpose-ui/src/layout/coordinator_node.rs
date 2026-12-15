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
            Self::Plain(layout, kind, words) => Source::Plain {
                index,
                kind,
                layout,
                words: layout.prepare(&words, at),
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
            *words = layout.prepare(&found, at);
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
    // old coordinator that stands for it, or a new one. A list is sorted in
    // place: the coordinators before `position` are the new ones.
    #[inline(never)]
    pub(super) fn rebuild(&mut self, layouts: &[(usize, Found<'_>)], at: PrepareAt) {
        let previous = std::mem::take(self);
        if let [(index, found)] = layouts {
            let taken = match previous {
                Self::One(mut node) => node.takes(*index, found, at).then_some(node),
                Self::Many(nodes) => nodes
                    .into_iter()
                    .find_map(|mut node| node.takes(*index, found, at).then_some(node)),
            };
            *self =
                Self::One(taken.unwrap_or_else(|| CoordinatorNode::new(found.source(*index, at))));
            return;
        }
        let mut list = match previous {
            Self::One(node) => {
                let mut list = Vec::with_capacity(layouts.len());
                if !layouts.is_empty() {
                    list.push(node);
                }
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
