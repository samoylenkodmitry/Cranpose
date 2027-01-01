// Packed plain modifier chain codec registry and decoded word views.

use std::{ops::Deref, sync::OnceLock};

use super::{InvalidationKind, NodeCapabilities, PLAIN_WORDS_MAX, PlainFns, PlainLayoutFns};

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
