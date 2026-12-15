// Compact inline storage for pure plain-element modifier chains inside
// `ModifierNodeChain` alongside `Empty`, `One`, and `Many` entries.

use std::{cell::RefCell, ops::Deref, rc::Rc};

use super::{
    HeldElement, InvalidationKind, ModifierNode, ModifierNodeEntry, NodeCapabilities, NodePath,
    PLAIN_WORDS_MAX, PlainFns, PlainLayoutFns,
};

/// Number of `u32` words held inline by a packed plain modifier chain (32 B).
pub const PACKED_CHAIN_WORDS: usize = 8;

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
    /// Union of capabilities of all elements encoded in `words`.
    pub capabilities: fn(&[u32; PACKED_CHAIN_WORDS]) -> NodeCapabilities,
    /// Capabilities of the element at `index`.
    pub entry_capabilities: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> NodeCapabilities,
    /// Union of capabilities from `index` to the tail.
    pub aggregate_from: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> NodeCapabilities,
    /// Decodes the plain element at `index` into its table and words.
    pub plain_entry: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> Option<PackedPlainEntry>,
    /// Decodes the plain layout element at `index` into its layout table and
    /// full `PLAIN_WORDS_MAX` word array (trailing words zeroed).
    pub plain_layout: fn(&[u32; PACKED_CHAIN_WORDS], usize) -> Option<PackedPlainLayout>,
    /// Records the invalidations needed when replacing `old` with `new`.
    pub diff_invalidations: PackedDiffInvalidationsFn,
}

#[derive(Default)]
pub(super) enum ChainEntries {
    #[default]
    Empty,
    One(ModifierNodeEntry),
    Packed {
        codec: &'static PackedChainCodec,
        words: [u32; PACKED_CHAIN_WORDS],
    },
    Many(Vec<ModifierNodeEntry>),
}

const _: () = assert!(
    size_of::<ChainEntries>() <= 48,
    "ChainEntries stays at most 48 B"
);

impl ChainEntries {
    #[inline]
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One(_) => 1,
            Self::Packed { codec, words } => (codec.len)(words),
            Self::Many(items) => items.len(),
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
            || matches!(self, Self::Many(items) if items.is_empty())
            || matches!(self, Self::Packed { codec, words } if (codec.len)(words) == 0)
    }

    #[inline]
    pub(super) fn is_packed(&self) -> bool {
        matches!(self, Self::Packed { .. })
    }

    #[inline]
    pub(super) fn packed_words(
        &self,
        expected: &'static PackedChainCodec,
    ) -> Option<&[u32; PACKED_CHAIN_WORDS]> {
        match self {
            Self::Packed { codec, words } if std::ptr::eq(*codec, expected) => Some(words),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn as_entry_slice(&self) -> &[ModifierNodeEntry] {
        match self {
            Self::Empty | Self::Packed { .. } => &[],
            Self::One(entry) => std::slice::from_ref(entry),
            Self::Many(items) => items.as_slice(),
        }
    }

    #[inline]
    pub(super) fn as_entry_slice_mut(&mut self) -> &mut [ModifierNodeEntry] {
        match self {
            Self::Empty | Self::Packed { .. } => &mut [],
            Self::One(entry) => std::slice::from_mut(entry),
            Self::Many(items) => items.as_mut_slice(),
        }
    }

    #[inline]
    pub(super) fn node_rc(&self, index: usize) -> Option<&Rc<RefCell<dyn ModifierNode>>> {
        self.as_entry_slice()
            .get(index)
            .and_then(ModifierNodeEntry::node)
    }

    #[inline]
    pub(super) fn plain_words(
        &self,
        index: usize,
    ) -> Option<(&'static PlainFns, PlainEntryWords<'_>)> {
        match self {
            Self::Packed { codec, words } => {
                let (fns, decoded) = (codec.plain_entry)(words, index)?;
                Some((fns, PlainEntryWords::new(decoded, fns.words())))
            }
            _ => self
                .as_entry_slice()
                .get(index)?
                .plain_words()
                .map(|(fns, slice)| (fns, PlainEntryWords::borrowed(slice))),
        }
    }

    #[inline]
    pub(super) fn plain_layout(
        &self,
        index: usize,
    ) -> Option<(Option<&'static PlainLayoutFns>, [u32; PLAIN_WORDS_MAX])> {
        match self {
            Self::Packed { codec, words } => (codec.plain_layout)(words, index),
            _ => self
                .as_entry_slice()
                .get(index)?
                .plain_layout()
                .map(|(layout, words)| (layout, *words)),
        }
    }

    #[inline]
    pub(super) fn held(&self, index: usize) -> HeldElement<'_> {
        match self {
            Self::Packed { codec, words } => {
                let (fns, decoded) = (codec.plain_entry)(words, index)
                    .expect("held element index within packed chain length");
                HeldElement::of_owned_words(fns, PlainEntryWords::new(decoded, fns.words()))
            }
            _ => self.as_entry_slice()[index].held(),
        }
    }

    #[inline]
    pub(super) fn order_at(&self, index: usize) -> (NodePath, NodeCapabilities, NodeCapabilities) {
        match self {
            Self::Packed { codec, words } => (
                NodePath::root(index),
                (codec.entry_capabilities)(words, index),
                (codec.aggregate_from)(words, index),
            ),
            _ => {
                let entry = &self.as_entry_slice()[index];
                (
                    NodePath::root(index),
                    entry.capabilities(),
                    entry.aggregate(),
                )
            }
        }
    }

    #[inline]
    pub(super) fn last_capabilities(&self) -> Option<NodeCapabilities> {
        match self {
            Self::Empty => None,
            Self::One(entry) => Some(entry.capabilities()),
            Self::Packed { codec, words } => {
                let len = (codec.len)(words);
                len.checked_sub(1)
                    .map(|last| (codec.entry_capabilities)(words, last))
            }
            Self::Many(items) => items.last().map(ModifierNodeEntry::capabilities),
        }
    }

    // Expands a `Packed` chain into concrete `ModifierNodeEntry::Plain` items
    // when reconciled against a non-packed element list.
    #[cold]
    #[inline(never)]
    pub(super) fn materialize_packed(&mut self) {
        let Self::Packed { codec, words } = *self else {
            return;
        };
        let len = (codec.len)(&words);
        if len == 0 {
            *self = Self::Empty;
            return;
        }
        if len == 1
            && let Some((fns, decoded)) = (codec.plain_entry)(&words, 0)
        {
            let mut entry = ModifierNodeEntry::from_plain_words(fns, decoded);
            entry.set_aggregate((codec.aggregate_from)(&words, 0));
            *self = Self::One(entry);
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
        *self = Self::Many(items);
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
            Self::Empty => {
                if additional > 1 {
                    *self = Self::Many(Vec::with_capacity(additional));
                }
            }
            Self::One(_) => {
                let Self::One(first) = std::mem::replace(self, Self::Empty) else {
                    return;
                };
                let mut items = Vec::with_capacity(1 + additional);
                items.push(first);
                *self = Self::Many(items);
            }
            Self::Many(items) => items.reserve_exact(additional),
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
            Self::Empty => *self = Self::One(value),
            Self::Many(items) => items.push(value),
            Self::One(_) => {
                let Self::One(first) = std::mem::replace(self, Self::Empty) else {
                    return;
                };
                *self = Self::Many(vec![first, value]);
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
            Self::Empty | Self::Packed { .. } => {}
            Self::One(_) => {
                if len == 0
                    && let Self::One(entry) = std::mem::replace(self, Self::Empty)
                {
                    on_drop(entry);
                }
            }
            Self::Many(items) => {
                if len < items.len() {
                    for entry in items.drain(len..) {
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
            Self::Empty | Self::Packed { .. } => Vec::new(),
            Self::One(_) => {
                if at == 0
                    && let Self::One(entry) = std::mem::replace(self, Self::Empty)
                {
                    return vec![entry];
                }
                Vec::new()
            }
            Self::Many(items) => items.split_off(at),
        }
    }

    pub(super) fn detach_and_clear(&mut self) {
        match std::mem::take(self) {
            Self::Empty | Self::Packed { .. } => {}
            Self::One(entry) => {
                entry.detach();
                if let Some(node) = entry.node() {
                    node.borrow()
                        .node_state()
                        .set_capabilities(NodeCapabilities::empty());
                }
            }
            Self::Many(items) => {
                for entry in items {
                    entry.detach();
                    if let Some(node) = entry.node() {
                        node.borrow()
                            .node_state()
                            .set_capabilities(NodeCapabilities::empty());
                    }
                }
            }
        }
    }
}

const _: () = assert!(
    size_of::<super::ModifierNodeChain>() <= 64,
    "ModifierNodeChain stays at most 64 B"
);

pub(super) fn update_from_packed(
    chain: &mut super::ModifierNodeChain,
    codec: &'static PackedChainCodec,
    words: [u32; PACKED_CHAIN_WORDS],
    context: &mut dyn super::ModifierNodeContext,
) {
    let new_caps = (codec.capabilities)(&words);
    match &mut chain.entries {
        ChainEntries::Empty => {
            chain.entries = ChainEntries::Packed { codec, words };
            chain.aggregated_capabilities = new_caps;
            chain.delegated_order = None;
            super::request_auto_invalidations(context, new_caps);
        }
        ChainEntries::Packed {
            codec: old_codec,
            words: old_words,
        } if std::ptr::eq(*old_codec, codec) => {
            if *old_words == words {
                return;
            }
            let old_snapshot = *old_words;
            *old_words = words;
            chain.aggregated_capabilities = new_caps;
            (codec.diff_invalidations)(&old_snapshot, &words, &mut |kind| {
                let caps = NodeCapabilities::for_invalidation(kind);
                context.push_active_capabilities(caps);
                context.invalidate(kind);
                context.pop_active_capabilities();
            });
        }
        _ => {
            let old_caps = chain.aggregated_capabilities;
            chain.entries.detach_and_clear();
            chain.entries = ChainEntries::Packed { codec, words };
            chain.aggregated_capabilities = new_caps;
            chain.delegated_order = None;
            super::request_auto_invalidations(context, old_caps | new_caps);
        }
    }
}
