// Inline `ModifierNodeChain` codec and direct readers for `Packed` plain
// modifiers: stores up to four built-in plain elements inside the 64-byte
// `ModifierNodeChain` with no heap `Vec<ModifierNodeEntry>` allocation and no
// unpack on set, slice collection, or layout coordinator walk.

use cranpose_foundation::{
    InvalidationKind, ModifierNodeChain, NodeCapabilities, PACKED_CHAIN_WORDS, PLAIN_WORDS_MAX,
    PackedChainCodec, PlainElement, PlainFns, PlainLayoutFns,
};

use super::{
    InPlaceReach, InPlaceUpdate,
    element_match::SetMatch,
    packed::{Packed, PackedOp},
};
use crate::modifier_nodes::{
    AlignmentElement, BackgroundElement, ClipToBoundsElement, CornerShapeElement, FillElement,
    FractionalOffsetElement, IntrinsicSizeElement, OffsetElement, PaddingElement, SizeElement,
    WeightElement,
};

pub(crate) static PACKED_CHAIN_CODEC: PackedChainCodec = PackedChainCodec {
    len: packed_len,
    capabilities: packed_capabilities,
    entry_capabilities: packed_entry_capabilities,
    aggregate_from: packed_aggregate_from,
    plain_entry: packed_plain_entry,
    plain_layout: packed_plain_layout,
    diff_invalidations: packed_diff_invalidations,
};

#[inline]
pub(crate) fn packed_of_chain(chain: &ModifierNodeChain) -> Option<Packed> {
    chain
        .packed_words(&PACKED_CHAIN_CODEC)
        .map(|words| Packed::from_chain_words(*words))
}

fn packed_len(words: &[u32; PACKED_CHAIN_WORDS]) -> usize {
    Packed::from_chain_words(*words).len()
}

fn packed_capabilities(words: &[u32; PACKED_CHAIN_WORDS]) -> NodeCapabilities {
    let packed = Packed::from_chain_words(*words);
    let mut caps = NodeCapabilities::empty();
    packed.for_each_op(|_, op| caps |= op.capabilities());
    caps
}

fn packed_entry_capabilities(words: &[u32; PACKED_CHAIN_WORDS], index: usize) -> NodeCapabilities {
    Packed::from_chain_words(*words)
        .op_at(index)
        .map_or(NodeCapabilities::empty(), |op| op.capabilities())
}

fn packed_aggregate_from(words: &[u32; PACKED_CHAIN_WORDS], index: usize) -> NodeCapabilities {
    let packed = Packed::from_chain_words(*words);
    let mut caps = NodeCapabilities::empty();
    packed.for_each_op(|i, op| {
        if i >= index {
            caps |= op.capabilities();
        }
    });
    caps
}

fn packed_plain_entry(
    words: &[u32; PACKED_CHAIN_WORDS],
    index: usize,
) -> Option<(&'static PlainFns, [u32; PLAIN_WORDS_MAX])> {
    Some(
        Packed::from_chain_words(*words)
            .op_at(index)?
            .encode_plain(),
    )
}

fn packed_plain_layout(
    words: &[u32; PACKED_CHAIN_WORDS],
    index: usize,
) -> Option<(Option<&'static PlainLayoutFns>, [u32; PLAIN_WORDS_MAX])> {
    let (fns, encoded) = packed_plain_entry(words, index)?;
    Some((fns.layout(), encoded))
}

fn emit_capabilities(caps: NodeCapabilities, emit: &mut dyn FnMut(InvalidationKind)) {
    if caps.contains(NodeCapabilities::LAYOUT) {
        emit(InvalidationKind::Layout);
    }
    if caps.contains(NodeCapabilities::DRAW) {
        emit(InvalidationKind::Draw);
    }
    if caps.contains(NodeCapabilities::POINTER_INPUT) {
        emit(InvalidationKind::PointerInput);
    }
    if caps.contains(NodeCapabilities::SEMANTICS) {
        emit(InvalidationKind::Semantics);
    }
    if caps.contains(NodeCapabilities::FOCUS) {
        emit(InvalidationKind::Focus);
    }
}

fn packed_diff_invalidations(
    old_words: &[u32; PACKED_CHAIN_WORDS],
    new_words: &[u32; PACKED_CHAIN_WORDS],
    emit: &mut dyn FnMut(InvalidationKind),
) {
    if old_words == new_words {
        return;
    }
    let old = Packed::from_chain_words(*old_words);
    let new = Packed::from_chain_words(*new_words);
    let (old_ops, old_len) = old.decode_all();
    let (new_ops, new_len) = new.decode_all();
    if old_len == new_len {
        let mut same_structure = true;
        let mut changed_kinds = [false; 5];
        for (a, b) in old_ops[..old_len].iter().zip(&new_ops[..new_len]) {
            let (Some(a), Some(b)) = (a, b) else {
                same_structure = false;
                break;
            };
            if !a.same_element_type(b) {
                same_structure = false;
                break;
            }
            if !a.same_value(b) {
                match b.update_invalidation() {
                    Some(kind) => mark_kind(&mut changed_kinds, kind),
                    None => mark_caps(&mut changed_kinds, b.capabilities()),
                }
            }
        }
        if same_structure {
            flush_kinds(changed_kinds, emit);
            return;
        }
    }
    emit_capabilities(
        packed_capabilities(old_words) | packed_capabilities(new_words),
        emit,
    );
}

fn mark_kind(flags: &mut [bool; 5], kind: InvalidationKind) {
    match kind {
        InvalidationKind::Layout => flags[0] = true,
        InvalidationKind::Draw => flags[1] = true,
        InvalidationKind::PointerInput => flags[2] = true,
        InvalidationKind::Semantics => flags[3] = true,
        InvalidationKind::Focus => flags[4] = true,
    }
}

fn mark_caps(flags: &mut [bool; 5], caps: NodeCapabilities) {
    if caps.contains(NodeCapabilities::LAYOUT) {
        flags[0] = true;
    }
    if caps.contains(NodeCapabilities::DRAW) {
        flags[1] = true;
    }
    if caps.contains(NodeCapabilities::POINTER_INPUT) {
        flags[2] = true;
    }
    if caps.contains(NodeCapabilities::SEMANTICS) {
        flags[3] = true;
    }
    if caps.contains(NodeCapabilities::FOCUS) {
        flags[4] = true;
    }
}

fn flush_kinds(flags: [bool; 5], emit: &mut dyn FnMut(InvalidationKind)) {
    const ORDER: [InvalidationKind; 5] = [
        InvalidationKind::Layout,
        InvalidationKind::Draw,
        InvalidationKind::PointerInput,
        InvalidationKind::Semantics,
        InvalidationKind::Focus,
    ];
    for (flag, kind) in flags.into_iter().zip(ORDER) {
        if flag {
            emit(kind);
        }
    }
}

pub(crate) fn match_packed_for_set(old: Packed, new: Packed) -> SetMatch {
    if old.same_encoding(&new) {
        return SetMatch {
            equal: true,
            structural: true,
            in_place: Some(InPlaceUpdate {
                reach: InPlaceReach::Node,
                elements: 0,
            }),
        };
    }
    let (old_ops, count) = old.decode_all();
    let (new_ops, new_len) = new.decode_all();
    let mut matched = SetMatch {
        equal: count == new_len,
        structural: count == new_len,
        in_place: (count == new_len).then_some(InPlaceUpdate {
            reach: InPlaceReach::Node,
            elements: 0,
        }),
    };
    if !matched.structural {
        return matched;
    }
    for (index, (a, b)) in old_ops[..count].iter().zip(&new_ops[..count]).enumerate() {
        let (Some(a), Some(b)) = (a, b) else {
            return SetMatch {
                equal: false,
                structural: false,
                in_place: None,
            };
        };
        if a.same_value(b) {
            continue;
        }
        matched.equal = false;
        let same_type = a.same_element_type(b);
        matched.structural &= same_type && a.capabilities() == NodeCapabilities::DRAW;
        if let Some(update) = &mut matched.in_place {
            match b.in_place_reach().filter(|_| same_type) {
                Some(InPlaceReach::Measure) => {
                    if update.reach == InPlaceReach::Node {
                        update.reach = InPlaceReach::Measure;
                    }
                    update.elements |= 1 << index;
                }
                Some(InPlaceReach::Resolved) => {
                    update.reach = InPlaceReach::Resolved;
                    update.elements |= 1 << index;
                }
                Some(InPlaceReach::Node) => {
                    update.elements |= 1 << index;
                }
                None => matched.in_place = None,
            }
        }
        if !matched.structural && matched.in_place.is_none() {
            break;
        }
    }
    matched
}

impl PackedOp {
    #[inline]
    pub(crate) fn capabilities(&self) -> NodeCapabilities {
        match self {
            Self::Background(_) => BackgroundElement::CAPABILITIES,
            Self::Corner(_) => CornerShapeElement::CAPABILITIES,
            Self::Size(_) => SizeElement::CAPABILITIES,
            Self::Weight(_) => WeightElement::CAPABILITIES,
            Self::Offset(_) => OffsetElement::CAPABILITIES,
            Self::FractionalOffset(_) => FractionalOffsetElement::CAPABILITIES,
            Self::Alignment(_) => AlignmentElement::CAPABILITIES,
            Self::Fill(_) => FillElement::CAPABILITIES,
            Self::Intrinsic(_) => IntrinsicSizeElement::CAPABILITIES,
            Self::Padding(_) => PaddingElement::CAPABILITIES,
            Self::ClipToBounds => ClipToBoundsElement::CAPABILITIES,
        }
    }

    #[inline]
    fn update_invalidation(&self) -> Option<InvalidationKind> {
        match self {
            Self::Background(_) => BackgroundElement::UPDATE_INVALIDATION,
            Self::Corner(_) => CornerShapeElement::UPDATE_INVALIDATION,
            Self::Size(_) => SizeElement::UPDATE_INVALIDATION,
            Self::Weight(_) => WeightElement::UPDATE_INVALIDATION,
            Self::Offset(_) => OffsetElement::UPDATE_INVALIDATION,
            Self::FractionalOffset(_) => FractionalOffsetElement::UPDATE_INVALIDATION,
            Self::Alignment(_) => AlignmentElement::UPDATE_INVALIDATION,
            Self::Fill(_) => FillElement::UPDATE_INVALIDATION,
            Self::Intrinsic(_) => IntrinsicSizeElement::UPDATE_INVALIDATION,
            Self::Padding(_) => PaddingElement::UPDATE_INVALIDATION,
            Self::ClipToBounds => ClipToBoundsElement::UPDATE_INVALIDATION,
        }
    }

    #[inline]
    fn in_place_reach(&self) -> Option<InPlaceReach> {
        match self {
            Self::Size(_) => Some(InPlaceReach::Measure),
            Self::Fill(_) => Some(InPlaceReach::Resolved),
            _ => None,
        }
    }

    #[inline]
    fn same_element_type(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    #[inline]
    fn same_value(&self, other: &Self) -> bool {
        if !self.same_element_type(other) {
            return false;
        }
        let (a_fns, a_words) = self.encode_plain();
        let (b_fns, b_words) = other.encode_plain();
        std::ptr::eq(a_fns, b_fns) && a_words == b_words
    }

    #[inline]
    pub(crate) fn encode_plain(&self) -> (&'static PlainFns, [u32; PLAIN_WORDS_MAX]) {
        match self {
            Self::Background(color) => PlainFns::encode(&BackgroundElement::new(*color)),
            Self::Corner(shape) => PlainFns::encode(&CornerShapeElement::new(*shape)),
            Self::Size(size) => PlainFns::encode(size),
            Self::Weight(weight) => PlainFns::encode(weight),
            Self::Offset(offset) => PlainFns::encode(offset),
            Self::FractionalOffset(offset) => PlainFns::encode(offset),
            Self::Alignment(alignment) => PlainFns::encode(alignment),
            Self::Fill(fill) => PlainFns::encode(fill),
            Self::Intrinsic(intrinsic) => PlainFns::encode(intrinsic),
            Self::Padding(padding) => PlainFns::encode(padding),
            Self::ClipToBounds => PlainFns::encode(&ClipToBoundsElement),
        }
    }
}
