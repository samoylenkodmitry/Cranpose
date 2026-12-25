// Compact inline storage for single-entry and pure plain-element modifier
// chains inside `ModifierNodeChain` (40 B) alongside `Many` and `Delegated`.

use std::{any::TypeId, cell::RefCell, ops::Deref, rc::Rc, sync::OnceLock};

use super::{
    ChainHeader, EntryElement, HeldElement, InvalidationKind, ModifierNode, ModifierNodeEntry,
    NodeCapabilities, NodePath, PLAIN_WORDS_MAX, PlainFns, PlainLayoutFns, SingleNodeRef,
};

/// Number of `u32` words held inline by a packed plain modifier chain (32 B).
pub const PACKED_CHAIN_WORDS: usize = 8;

pub(super) const MAX_PACKED_CODECS: usize = 8;

static PACKED_CODECS: [OnceLock<&'static PackedChainCodec>; MAX_PACKED_CODECS] =
    [const { OnceLock::new() }; MAX_PACKED_CODECS];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PackedCodecId(pub(super) u8);

impl PackedCodecId {
    #[inline]
    pub(super) fn register(codec: &'static PackedChainCodec) -> Self {
        if let Some(first) = PACKED_CODECS[0].get()
            && std::ptr::eq(*first, codec)
        {
            return Self(0);
        }
        Self::register_slow(codec)
    }

    #[cold]
    #[inline(never)]
    fn register_slow(codec: &'static PackedChainCodec) -> Self {
        for (index, slot) in PACKED_CODECS.iter().enumerate() {
            if let Some(existing) = slot.get() {
                if std::ptr::eq(*existing, codec) {
                    return Self(u8::try_from(index).expect("codec index fits u8"));
                }
                continue;
            }
            if slot.set(codec).is_ok()
                || slot
                    .get()
                    .is_some_and(|existing| std::ptr::eq(*existing, codec))
            {
                return Self(u8::try_from(index).expect("codec index fits u8"));
            }
        }
        panic!("more than {MAX_PACKED_CODECS} PackedChainCodec instances registered");
    }

    #[inline]
    pub(super) fn codec(self) -> &'static PackedChainCodec {
        let slot = if self.0 == 0 {
            &PACKED_CODECS[0]
        } else {
            &PACKED_CODECS[usize::from(self.0)]
        };
        match slot.get() {
            Some(codec) => codec,
            None => missing_packed_codec(),
        }
    }
}

#[cold]
#[inline(never)]
fn missing_packed_codec() -> ! {
    panic!("registered PackedCodecId resolves to its codec")
}

/// A plain element's value words: borrowed directly from an unpacked chain
/// entry with zero copying, or held inline when decoded from a packed chain.
#[derive(Clone, Copy, Debug)]
pub struct PlainEntryWords<'a>(PlainEntryWordsKind<'a>);

#[derive(Clone, Copy, Debug)]
enum PlainEntryWordsKind<'a> {
    Borrowed(&'a [u32]),
    Inline {
        words: [u32; PLAIN_WORDS_MAX],
        len: u8,
    },
}

impl<'a> PlainEntryWords<'a> {
    /// Packs the first `len` words of `words` (`len <= PLAIN_WORDS_MAX`).
    #[inline]
    pub fn new(words: [u32; PLAIN_WORDS_MAX], len: usize) -> Self {
        debug_assert!(
            len <= PLAIN_WORDS_MAX,
            "plain element word count fits in PLAIN_WORDS_MAX"
        );
        Self(PlainEntryWordsKind::Inline {
            words,
            len: u8::try_from(len).unwrap_or(0),
        })
    }

    /// Borrows an unpacked entry's words without copying.
    #[inline]
    pub fn borrowed(src: &'a [u32]) -> Self {
        Self(PlainEntryWordsKind::Borrowed(src))
    }

    /// Returns the element's populated words as a slice.
    #[inline]
    pub fn as_slice(&self) -> &[u32] {
        match &self.0 {
            PlainEntryWordsKind::Borrowed(slice) => slice,
            PlainEntryWordsKind::Inline { words, len } => &words[..usize::from(*len)],
        }
    }
}

impl PartialEq for PlainEntryWords<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for PlainEntryWords<'_> {}

impl Deref for PlainEntryWords<'_> {
    type Target = [u32];

    #[inline]
    fn deref(&self) -> &[u32] {
        self.as_slice()
    }
}

/// Decoded plain element table and words returned by [`PackedChainCodec::plain_entry`].
pub type PackedPlainEntry = (&'static PlainFns, [u32; PLAIN_WORDS_MAX]);

/// Decoded optional plain layout table and words returned by [`PackedChainCodec::plain_layout`].
pub type PackedPlainLayout = (Option<&'static PlainLayoutFns>, [u32; PLAIN_WORDS_MAX]);

/// Callback type for [`PackedChainCodec::diff_invalidations`].
pub type PackedDiffInvalidationsFn =
    fn(&[u32; PACKED_CHAIN_WORDS], &[u32; PACKED_CHAIN_WORDS], &mut dyn FnMut(InvalidationKind));

/// Operations on a 32-byte packed representation of pure plain modifier
/// elements stored directly inside [`super::ModifierNodeChain`].
pub struct PackedChainCodec {
    /// Number of plain elements encoded in `words`.
    pub len: fn(&[u32; PACKED_CHAIN_WORDS]) -> usize,
    /// Union of capabilities of all elements in `words`.
    pub capabilities: fn(&[u32; PACKED_CHAIN_WORDS]) -> NodeCapabilities,
    /// Capabilities of the element at `index`.
    pub entry_capabilities: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> NodeCapabilities,
    /// Union of capabilities from `index` to the tail.
    pub aggregate_from: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> NodeCapabilities,
    /// Decodes the plain element table and words at `index`.
    pub plain_entry: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> Option<PackedPlainEntry>,
    /// Decodes the plain layout table and words at `index`.
    pub plain_layout: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> Option<PackedPlainLayout>,
    /// Emits invalidation kinds for elements that differ between `old` and `new`.
    pub diff_invalidations: PackedDiffInvalidationsFn,
}

pub(super) struct DelegatedEntries {
    pub(super) entries: Vec<ModifierNodeEntry>,
    pub(super) order: Vec<(NodePath, NodeCapabilities, NodeCapabilities)>,
}

pub(super) enum ChainEntries {
    Empty(ChainHeader),
    OneNode {
        header: ChainHeader,
        element: EntryElement,
        node: Rc<RefCell<dyn ModifierNode>>,
    },
    OnePlain {
        header: ChainHeader,
        fns: &'static PlainFns,
        words: [u32; PLAIN_WORDS_MAX],
    },
    Packed {
        header: ChainHeader,
        words: [u32; PACKED_CHAIN_WORDS],
    },
    Many {
        header: ChainHeader,
        items: Vec<ModifierNodeEntry>,
    },
    // Boxed together because almost no chains hold delegating modifier nodes.
    Delegated {
        header: ChainHeader,
        inner: Box<DelegatedEntries>,
    },
}

impl Default for ChainEntries {
    #[inline]
    fn default() -> Self {
        Self::Empty(ChainHeader::default())
    }
}

const _: () = assert!(
    size_of::<ChainEntries>() <= 40,
    "ChainEntries stays at most 40 B"
);

macro_rules! chain_header {
    ($entries:expr) => {
        match $entries {
            ChainEntries::Empty(header)
            | ChainEntries::OneNode { header, .. }
            | ChainEntries::OnePlain { header, .. }
            | ChainEntries::Packed { header, .. }
            | ChainEntries::Many { header, .. }
            | ChainEntries::Delegated { header, .. } => header,
        }
    };
}

impl ChainEntries {
    #[inline]
    pub(super) fn empty() -> Self {
        Self::Empty(ChainHeader::default())
    }

    #[inline]
    pub(super) fn header(&self) -> &ChainHeader {
        chain_header!(self)
    }

    #[inline]
    pub(super) fn header_mut(&mut self) -> &mut ChainHeader {
        chain_header!(self)
    }

    #[inline]
    pub(super) fn capabilities(&self) -> NodeCapabilities {
        self.header().capabilities()
    }

    #[inline]
    pub(super) fn set_capabilities(&mut self, caps: NodeCapabilities) {
        self.header_mut().set_capabilities(caps);
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Empty(_) => 0,
            Self::OneNode { .. } | Self::OnePlain { .. } => 1,
            Self::Packed { header, words } => (header.codec().codec().len)(words),
            Self::Many { items, .. } => items.len(),
            Self::Delegated { inner, .. } => inner.entries.len(),
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty(_))
            || matches!(self, Self::Many { items, .. } if items.is_empty())
            || matches!(self, Self::Delegated { inner, .. } if inner.entries.is_empty())
            || matches!(self, Self::Packed { header, words } if (header.codec().codec().len)(words) == 0)
    }

    #[inline]
    pub(super) fn is_packed(&self) -> bool {
        matches!(self, Self::Packed { .. })
    }

    #[inline]
    pub(super) fn has_materialized(&self) -> bool {
        match self {
            Self::Empty(_) | Self::Packed { .. } => false,
            Self::OneNode { .. } | Self::OnePlain { .. } => true,
            Self::Many { items, .. } => !items.is_empty(),
            Self::Delegated { inner, .. } => !inner.entries.is_empty(),
        }
    }

    #[inline]
    pub(super) fn packed_words(
        &self,
        expected: &'static PackedChainCodec,
    ) -> Option<&[u32; PACKED_CHAIN_WORDS]> {
        match self {
            Self::Packed { header, words } if std::ptr::eq(header.codec().codec(), expected) => {
                Some(words)
            }
            _ => None,
        }
    }

    #[inline]
    pub(super) fn delegated_order(
        &self,
    ) -> Option<&[(NodePath, NodeCapabilities, NodeCapabilities)]> {
        match self {
            Self::Delegated { inner, .. } => Some(inner.order.as_slice()),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn node_rc(&self, index: usize) -> Option<&Rc<RefCell<dyn ModifierNode>>> {
        match self {
            Self::OneNode { node, .. } if index == 0 => Some(node),
            Self::Many { items, .. } => items.get(index).and_then(ModifierNodeEntry::node),
            Self::Delegated { inner, .. } => {
                inner.entries.get(index).and_then(ModifierNodeEntry::node)
            }
            _ => None,
        }
    }

    #[inline]
    pub(super) fn for_each_node(&self, mut f: impl FnMut(&Rc<RefCell<dyn ModifierNode>>)) {
        match self {
            Self::OneNode { node, .. } => f(node),
            Self::Many { items, .. } => {
                for entry in items {
                    if let Some(node) = entry.node() {
                        f(node);
                    }
                }
            }
            Self::Delegated { inner, .. } => {
                for entry in &inner.entries {
                    if let Some(node) = entry.node() {
                        f(node);
                    }
                }
            }
            Self::Empty(_) | Self::OnePlain { .. } | Self::Packed { .. } => {}
        }
    }

    #[inline]
    pub(super) fn any_node(
        &self,
        mut f: impl FnMut(&Rc<RefCell<dyn ModifierNode>>) -> bool,
    ) -> bool {
        match self {
            Self::OneNode { node, .. } => f(node),
            Self::Many { items, .. } => items.iter().filter_map(ModifierNodeEntry::node).any(f),
            Self::Delegated { inner, .. } => inner
                .entries
                .iter()
                .filter_map(ModifierNodeEntry::node)
                .any(f),
            Self::Empty(_) | Self::OnePlain { .. } | Self::Packed { .. } => false,
        }
    }

    #[inline]
    pub(super) fn plain_words(
        &self,
        index: usize,
    ) -> Option<(&'static PlainFns, PlainEntryWords<'_>)> {
        match self {
            Self::OnePlain { fns, words, .. } if index == 0 => {
                Some((*fns, PlainEntryWords::borrowed(&words[..fns.words()])))
            }
            Self::Packed { header, words } => {
                let (fns, decoded) = (header.codec().codec().plain_entry)(words, index)?;
                Some((fns, PlainEntryWords::new(decoded, fns.words())))
            }
            Self::Many { items, .. } => items
                .get(index)?
                .plain_words()
                .map(|(fns, slice)| (fns, PlainEntryWords::borrowed(slice))),
            Self::Delegated { inner, .. } => inner
                .entries
                .get(index)?
                .plain_words()
                .map(|(fns, slice)| (fns, PlainEntryWords::borrowed(slice))),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn plain_layout(
        &self,
        index: usize,
    ) -> Option<(Option<&'static PlainLayoutFns>, [u32; PLAIN_WORDS_MAX])> {
        match self {
            Self::OnePlain { fns, words, .. } if index == 0 => Some((fns.layout(), *words)),
            Self::Packed { header, words } => (header.codec().codec().plain_layout)(words, index),
            Self::Many { items, .. } => items
                .get(index)?
                .plain_layout()
                .map(|(layout, words)| (layout, *words)),
            Self::Delegated { inner, .. } => inner
                .entries
                .get(index)?
                .plain_layout()
                .map(|(layout, words)| (layout, *words)),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn held(&self, index: usize) -> HeldElement<'_> {
        match self {
            Self::OneNode {
                header,
                element,
                node,
            } => {
                debug_assert_eq!(index, 0, "single-entry chain has only index 0");
                element.view(node, header.capabilities())
            }
            Self::OnePlain { fns, words, .. } => {
                debug_assert_eq!(index, 0, "single-entry chain has only index 0");
                HeldElement::of_words(fns, &words[..fns.words()])
            }
            Self::Packed { header, words } => {
                let (fns, decoded) = (header.codec().codec().plain_entry)(words, index)
                    .expect("held element index within packed chain length");
                HeldElement::of_owned_words(fns, PlainEntryWords::new(decoded, fns.words()))
            }
            Self::Many { items, .. } => items[index].held(),
            Self::Delegated { inner, .. } => inner.entries[index].held(),
            Self::Empty(_) => panic!("held element index {index} out of bounds for empty chain"),
        }
    }

    #[inline]
    pub(super) fn order_at(&self, index: usize) -> (NodePath, NodeCapabilities, NodeCapabilities) {
        match self {
            Self::OneNode { header, .. } => {
                debug_assert_eq!(index, 0, "single-entry chain has only index 0");
                let caps = header.capabilities();
                (NodePath::root(0), caps, caps)
            }
            Self::OnePlain { fns, .. } => {
                debug_assert_eq!(index, 0, "single-entry chain has only index 0");
                let caps = fns.capabilities();
                (NodePath::root(0), caps, caps)
            }
            Self::Packed { header, words } => {
                let codec = header.codec().codec();
                (
                    NodePath::root(index),
                    (codec.entry_capabilities)(words, index),
                    (codec.aggregate_from)(words, index),
                )
            }
            Self::Many { items, .. } => {
                let entry = &items[index];
                (
                    NodePath::root(index),
                    entry.capabilities(),
                    entry.aggregate(),
                )
            }
            Self::Delegated { inner, .. } => inner.order[index],
            Self::Empty(_) => panic!("order index {index} out of bounds for empty chain"),
        }
    }

    #[inline]
    pub(super) fn last_capabilities(&self) -> Option<NodeCapabilities> {
        match self {
            Self::Empty(_) => None,
            Self::OneNode { header, .. } => Some(header.capabilities()),
            Self::OnePlain { fns, .. } => Some(fns.capabilities()),
            Self::Packed { header, words } => {
                let codec = header.codec().codec();
                let len = (codec.len)(words);
                len.checked_sub(1)
                    .map(|last| (codec.entry_capabilities)(words, last))
            }
            Self::Many { items, .. } => items.last().map(ModifierNodeEntry::capabilities),
            Self::Delegated { inner, .. } => {
                inner.entries.last().map(ModifierNodeEntry::capabilities)
            }
        }
    }

    // Runs `f` on the entry at `index`, reconstructing the temporary
    // `ModifierNodeEntry` on the stack for single-entry chains.
    #[inline]
    pub(super) fn update_at<R>(
        &mut self,
        index: usize,
        f: impl FnOnce(&mut ModifierNodeEntry) -> R,
    ) -> R {
        match self {
            Self::Many { items, .. } => f(&mut items[index]),
            Self::Delegated { inner, .. } => f(&mut inner.entries[index]),
            Self::OneNode { .. } | Self::OnePlain { .. } => {
                debug_assert_eq!(index, 0, "single-entry chain has only index 0");
                let (mut header, mut entry) = self.take_single();
                let result = f(&mut entry);
                header.set_capabilities(entry.capabilities());
                *self = Self::from_single(header, entry);
                result
            }
            Self::Empty(_) | Self::Packed { .. } => {
                panic!("update_at index {index} on empty or packed chain")
            }
        }
    }

    fn take_single(&mut self) -> (ChainHeader, ModifierNodeEntry) {
        let placeholder = Self::Empty(self.header().clone_meta());
        match std::mem::replace(self, placeholder) {
            Self::OneNode {
                header,
                element,
                node,
            } => {
                let caps = header.capabilities();
                (
                    header,
                    ModifierNodeEntry::Node {
                        element,
                        node,
                        capabilities: caps,
                        aggregate: caps,
                    },
                )
            }
            Self::OnePlain { header, fns, words } => (
                header,
                ModifierNodeEntry::Plain {
                    fns,
                    words,
                    aggregate: fns.capabilities(),
                },
            ),
            _ => unreachable!("take_single only called for OneNode or OnePlain"),
        }
    }

    fn from_single(mut header: ChainHeader, entry: ModifierNodeEntry) -> Self {
        header.set_capabilities(entry.capabilities());
        match entry {
            ModifierNodeEntry::Node { element, node, .. } => Self::OneNode {
                header,
                element,
                node,
            },
            ModifierNodeEntry::Plain { fns, words, .. } => Self::OnePlain { header, fns, words },
        }
    }

    // Expands a `Packed` chain into concrete `ModifierNodeEntry::Plain` items
    // when reconciled against a non-packed element list.
    #[cold]
    #[inline(never)]
    pub(super) fn materialize_packed(&mut self) {
        let (header, words) = match self {
            Self::Packed { header, words } => (header.clone_meta(), *words),
            _ => return,
        };
        let codec = header.codec().codec();
        let len = (codec.len)(&words);
        if len == 0 {
            *self = Self::Empty(header);
            return;
        }
        if len == 1
            && let Some((fns, decoded)) = (codec.plain_entry)(&words, 0)
        {
            *self = Self::OnePlain {
                header,
                fns,
                words: decoded,
            };
            return;
        }
        let mut items = Vec::with_capacity(len);
        for index in 0..len {
            if let Some((fns, decoded)) = (codec.plain_entry)(&words, index) {
                let mut entry = ModifierNodeEntry::from_plain_words(fns, decoded);
                entry.set_aggregate((codec.aggregate_from)(&words, index));
                items.push(entry);
            }
        }
        *self = Self::Many { header, items };
    }

    pub(super) fn reserve_exact(&mut self, additional: usize) {
        debug_assert!(
            !self.is_packed(),
            "packed chains materialize before mutation"
        );
        if additional == 0 {
            return;
        }
        match self {
            Self::Empty(header) => {
                if additional > 1 {
                    let header = header.clone_meta();
                    *self = Self::Many {
                        header,
                        items: Vec::with_capacity(additional),
                    };
                }
            }
            Self::OneNode { .. } | Self::OnePlain { .. } => {
                let (header, first) = self.take_single();
                let mut items = Vec::with_capacity(1 + additional);
                items.push(first);
                *self = Self::Many { header, items };
            }
            Self::Many { items, .. } => items.reserve_exact(additional),
            Self::Delegated { inner, .. } => inner.entries.reserve_exact(additional),
            Self::Packed { .. } => {}
        }
    }

    #[inline]
    pub(super) fn push(&mut self, value: ModifierNodeEntry) {
        debug_assert!(
            !self.is_packed(),
            "packed chains materialize before mutation"
        );
        match self {
            Self::Empty(header) => {
                let header = header.clone_meta();
                *self = Self::from_single(header, value);
            }
            Self::Many { items, .. } => items.push(value),
            Self::Delegated { inner, .. } => inner.entries.push(value),
            Self::OneNode { .. } | Self::OnePlain { .. } => {
                let (header, first) = self.take_single();
                *self = Self::Many {
                    header,
                    items: vec![first, value],
                };
            }
            Self::Packed { .. } => {}
        }
    }

    pub(super) fn truncate_with(&mut self, len: usize, mut on_drop: impl FnMut(ModifierNodeEntry)) {
        debug_assert!(
            !self.is_packed(),
            "packed chains materialize before mutation"
        );
        match self {
            Self::Empty(_) | Self::Packed { .. } => {}
            Self::OneNode { .. } | Self::OnePlain { .. } => {
                if len == 0 {
                    let (_, entry) = self.take_single();
                    on_drop(entry);
                }
            }
            Self::Many { items, .. } => {
                if len < items.len() {
                    for entry in items.drain(len..) {
                        on_drop(entry);
                    }
                }
            }
            Self::Delegated { inner, .. } => {
                if len < inner.entries.len() {
                    for entry in inner.entries.drain(len..) {
                        on_drop(entry);
                    }
                }
            }
        }
    }

    pub(super) fn split_off_vec(&mut self, at: usize) -> Vec<ModifierNodeEntry> {
        debug_assert!(
            !self.is_packed(),
            "packed chains materialize before mutation"
        );
        match self {
            Self::Empty(_) | Self::Packed { .. } => Vec::new(),
            Self::OneNode { .. } | Self::OnePlain { .. } => {
                if at == 0 {
                    let (_, entry) = self.take_single();
                    return vec![entry];
                }
                Vec::new()
            }
            Self::Many { items, .. } => items.split_off(at),
            Self::Delegated { inner, .. } => inner.entries.split_off(at),
        }
    }

    // Transitions a `Delegated` chain back into `Many`/`One`/`Empty` when no
    // node delegates anymore.
    pub(super) fn clear_delegated_order(&mut self) {
        if !matches!(self, Self::Delegated { .. }) {
            return;
        }
        let placeholder = Self::Empty(self.header().clone_meta());
        let Self::Delegated { header, mut inner } = std::mem::replace(self, placeholder) else {
            return;
        };
        match inner.entries.len() {
            0 => *self = Self::Empty(header),
            1 => {
                let entry = inner.entries.pop().expect("len is 1");
                *self = Self::from_single(header, entry);
            }
            _ => {
                *self = Self::Many {
                    header,
                    items: inner.entries,
                };
            }
        }
    }

    // Promotes `self` into `Delegated` and returns its entries and cleared
    // delegate order vector for population.
    pub(super) fn ensure_delegated(
        &mut self,
    ) -> (
        &[ModifierNodeEntry],
        &mut Vec<(NodePath, NodeCapabilities, NodeCapabilities)>,
    ) {
        if !matches!(self, Self::Delegated { .. }) {
            let placeholder = Self::Empty(self.header().clone_meta());
            let (header, entries) = match std::mem::replace(self, placeholder) {
                Self::Empty(header) | Self::Packed { header, .. } => (header, Vec::new()),
                Self::OneNode {
                    header,
                    element,
                    node,
                } => {
                    let caps = header.capabilities();
                    (
                        header,
                        vec![ModifierNodeEntry::Node {
                            element,
                            node,
                            capabilities: caps,
                            aggregate: caps,
                        }],
                    )
                }
                Self::OnePlain { header, fns, words } => (
                    header,
                    vec![ModifierNodeEntry::Plain {
                        fns,
                        words,
                        aggregate: fns.capabilities(),
                    }],
                ),
                Self::Many { header, items } => (header, items),
                Self::Delegated { .. } => unreachable!(),
            };
            *self = Self::Delegated {
                header,
                inner: Box::new(DelegatedEntries {
                    entries,
                    order: Vec::new(),
                }),
            };
        }
        let Self::Delegated { inner, .. } = self else {
            unreachable!()
        };
        inner.order.clear();
        (&inner.entries, &mut inner.order)
    }

    pub(super) fn link_aggregates(&mut self) {
        let aggregate = match self {
            Self::Empty(_) => NodeCapabilities::empty(),
            Self::OneNode { header, .. } => header.capabilities(),
            Self::OnePlain { fns, .. } => fns.capabilities(),
            Self::Packed { header, words } => (header.codec().codec().capabilities)(words),
            Self::Many { items, .. } => {
                let mut aggregate = NodeCapabilities::empty();
                for entry in items.iter_mut().rev() {
                    aggregate |= entry.capabilities();
                    entry.set_aggregate(aggregate);
                }
                aggregate
            }
            Self::Delegated { inner, .. } => {
                let mut aggregate = NodeCapabilities::empty();
                for (_, caps, aggregate_child) in inner.order.iter_mut().rev() {
                    aggregate |= *caps;
                    *aggregate_child = aggregate;
                }
                aggregate
            }
        };
        self.set_capabilities(aggregate);
    }

    pub(super) fn detach_and_clear(&mut self) {
        let mut header = self.header().clone_meta();
        header.set_capabilities(NodeCapabilities::empty());
        match std::mem::replace(self, Self::Empty(header)) {
            Self::Empty(_) | Self::OnePlain { .. } | Self::Packed { .. } => {}
            Self::OneNode { node, .. } => {
                super::detach_node_tree(&mut *node.borrow_mut());
                node.borrow()
                    .node_state()
                    .set_capabilities(NodeCapabilities::empty());
            }
            Self::Many { items, .. } => detach_vec(items),
            Self::Delegated { inner, .. } => detach_vec(inner.entries),
        }
    }

    #[inline]
    pub(super) fn single_node_without_locals(&self) -> Option<&Rc<RefCell<dyn ModifierNode>>> {
        match self {
            Self::OneNode { header, node, .. }
                if !header
                    .capabilities()
                    .contains(NodeCapabilities::MODIFIER_LOCALS) =>
            {
                Some(node)
            }
            _ => None,
        }
    }

    #[inline]
    pub(super) fn sole_node_with_plain_layout(
        &self,
        node_type: TypeId,
        disallowed_plain_before: TypeId,
    ) -> Option<(SingleNodeRef<'_>, Option<u32>)> {
        match self {
            Self::OneNode { element, node, .. } if element.matches_node_type(node_type) => {
                Some((SingleNodeRef(node), None))
            }
            Self::Many { items, .. } => {
                sole_node_in_entries(items, node_type, disallowed_plain_before)
                    .map(|(node, ordinal)| (node, Some(ordinal)))
            }
            _ => None,
        }
    }
}

fn detach_vec(items: Vec<ModifierNodeEntry>) {
    for entry in items {
        entry.detach();
        if let Some(node) = entry.node() {
            node.borrow()
                .node_state()
                .set_capabilities(NodeCapabilities::empty());
        }
    }
}

const _: () = assert!(
    size_of::<super::ModifierNodeChain>() <= 40,
    "ModifierNodeChain stays at most 40 B"
);

pub(super) fn update_from_packed(
    chain: &mut super::ModifierNodeChain,
    codec: &'static PackedChainCodec,
    words: [u32; PACKED_CHAIN_WORDS],
    context: &mut dyn super::ModifierNodeContext,
) {
    let new_caps = (codec.capabilities)(&words);
    let codec_id = PackedCodecId::register(codec);
    match &mut chain.entries {
        ChainEntries::Empty(header) => {
            let mut header = header.clone_meta();
            header.set_codec(codec_id);
            header.set_capabilities(new_caps);
            chain.entries = ChainEntries::Packed { header, words };
            super::request_auto_invalidations(context, new_caps);
        }
        ChainEntries::Packed {
            header,
            words: old_words,
        } if header.codec() == codec_id => {
            if *old_words == words {
                return;
            }
            let old_snapshot = *old_words;
            *old_words = words;
            header.set_capabilities(new_caps);
            (codec.diff_invalidations)(&old_snapshot, &words, &mut |kind| {
                let caps = NodeCapabilities::for_invalidation(kind);
                context.push_active_capabilities(caps);
                context.invalidate(kind);
                context.pop_active_capabilities();
            });
        }
        _ => {
            let old_caps = chain.entries.capabilities();
            chain.entries.detach_and_clear();
            let mut header = chain.entries.header().clone_meta();
            header.set_codec(codec_id);
            header.set_capabilities(new_caps);
            chain.entries = ChainEntries::Packed { header, words };
            super::request_auto_invalidations(context, old_caps | new_caps);
        }
    }
}

#[inline(never)]
fn sole_node_in_entries(
    items: &[ModifierNodeEntry],
    node_type: TypeId,
    disallowed_plain_before: TypeId,
) -> Option<(SingleNodeRef<'_>, u32)> {
    let mut found: Option<(SingleNodeRef<'_>, u32)> = None;
    let mut layout_ordinal = 0u32;
    for entry in items {
        match entry {
            ModifierNodeEntry::Plain { fns, .. } => {
                let caps = fns.capabilities();
                if caps.intersects(NodeCapabilities::DRAW | NodeCapabilities::POINTER_INPUT) {
                    return None;
                }
                if found.is_none() && fns.element_type() == disallowed_plain_before {
                    return None;
                }
                if caps.contains(NodeCapabilities::LAYOUT) {
                    layout_ordinal += 1;
                }
            }
            ModifierNodeEntry::Node {
                element,
                node,
                capabilities,
                ..
            } => {
                if found.is_some() || !element.matches_node_type(node_type) {
                    return None;
                }
                found = Some((SingleNodeRef(node), layout_ordinal));
                if capabilities.contains(NodeCapabilities::LAYOUT) {
                    layout_ordinal += 1;
                }
            }
        }
    }
    found
}
