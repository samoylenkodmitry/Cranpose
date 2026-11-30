// Compact inline storage for up to four built-in plain modifier elements in 32 bytes.
//
// Opcodes and packed word offsets stay private to this module; callers build and read
// packed chains through the typed [`Plain`] enum.

use cranpose_foundation::{DynModifierElement, PlainElement, plain_element};
use cranpose_ui_layout::IntrinsicSize;

use super::{Color, EdgeInsets, RoundedCornerShape, elements::ModifierElements};
use crate::modifier_nodes::{
    AlignmentElement, BackgroundElement, ClipToBoundsElement, CornerShapeElement, FillElement,
    FractionalOffsetElement, IntrinsicSizeElement, OffsetElement, PaddingElement, SizeElement,
    WeightElement,
};

const PACKED_WORDS: usize = 7;
const MAX_OPS: usize = 4;
const OP_BITS: u32 = 6;
const OP_MASK: u32 = (1 << OP_BITS) - 1;
const SUB_BITS: u32 = 2;
const SUB_MASK: u32 = (1 << SUB_BITS) - 1;

const _: () = assert!(MAX_OPS as u32 * OP_BITS <= 24);

#[derive(Clone, Copy)]
#[repr(u8)]
enum Room {
    Zero = 0,
}

#[derive(Clone, Copy)]
#[repr(u8)]
enum Tag {
    Background = 1,
    Corner = 2,
    Size = 3,
    Weight = 4,
    Offset = 5,
    FractionalOffset = 6,
    Alignment = 7,
    FillFull = 8,
    FillFraction = 9,
    Intrinsic = 10,
    Padding = 11,
    ClipToBounds = 12,
}

const TAG_TABLE: [Option<Tag>; 16] = [
    None,
    Some(Tag::Background),
    Some(Tag::Corner),
    Some(Tag::Size),
    Some(Tag::Weight),
    Some(Tag::Offset),
    Some(Tag::FractionalOffset),
    Some(Tag::Alignment),
    Some(Tag::FillFull),
    Some(Tag::FillFraction),
    Some(Tag::Intrinsic),
    Some(Tag::Padding),
    Some(Tag::ClipToBounds),
    None,
    None,
    None,
];

impl Tag {
    const fn code(self, sub: u8) -> u32 {
        ((self as u32) << SUB_BITS) | (sub as u32 & SUB_MASK)
    }

    const fn words(self, sub: u8) -> usize {
        match self {
            Self::Background => 4,
            Self::Corner => {
                if sub == 0 {
                    1
                } else {
                    4
                }
            }
            Self::Size => match sub {
                0 => 2,
                1 | 2 => 1,
                _ => 5,
            },
            Self::Weight | Self::Alignment | Self::FillFraction => 1,
            Self::Offset | Self::FractionalOffset => 2,
            Self::FillFull | Self::Intrinsic | Self::ClipToBounds => 0,
            Self::Padding => match sub {
                0 => 1,
                1 => 2,
                _ => 4,
            },
        }
    }
}

const WORD_LEN: [u8; 64] = {
    let mut table = [0u8; 64];
    let mut code = 0usize;
    while code < 64 {
        if let Some(tag) = TAG_TABLE[code >> SUB_BITS] {
            let w = tag.words((code & SUB_MASK as usize) as u8);
            assert!(w <= PACKED_WORDS);
            table[code] = w as u8;
        }
        code += 1;
    }
    table
};

const _: () = {
    assert!(SizeElement::WORDS == 5);
    assert!(AlignmentElement::WORDS == 1);
};

#[derive(Clone, Copy)]
pub(super) enum CornerSpec {
    Uniform(f32),
    Shape(RoundedCornerShape),
}

#[derive(Clone)]
pub(super) enum SizeSpec {
    Exact(f32, f32),
    Width(f32),
    Height(f32),
    Full(SizeElement),
}

#[derive(Clone, Copy)]
pub(super) enum FillAxis {
    Width,
    Height,
    Size,
}

#[derive(Clone, Copy)]
pub(super) enum IntrinsicSpec {
    Width(IntrinsicSize),
    Height(IntrinsicSize),
}

#[derive(Clone, Copy)]
pub(super) enum PaddingSpec {
    Uniform(f32),
    Symmetric { horizontal: f32, vertical: f32 },
    Each(EdgeInsets),
}

// Typed view of the built-in plain elements that [`Packed`] encodes.
#[derive(Clone)]
pub(super) enum Plain {
    Background(Color),
    Corner(CornerSpec),
    Size(SizeSpec),
    Weight { weight: f32, fill: bool },
    Offset { x: f32, y: f32, rtl_aware: bool },
    FractionalOffset(f32, f32),
    Alignment(AlignmentElement),
    Fill(FillAxis, f32),
    Intrinsic(IntrinsicSpec),
    Padding(PaddingSpec),
    ClipToBounds,
}

impl Plain {
    #[inline]
    pub(super) fn to_dyn_element(&self) -> DynModifierElement {
        match self {
            Self::Background(color) => plain_element(&BackgroundElement::new(*color)),
            Self::Corner(spec) => plain_element(&corner_element(*spec)),
            Self::Size(spec) => size_to_dyn(spec),
            Self::Weight { weight, fill } => plain_element(&WeightElement::new(*weight, *fill)),
            Self::Offset { x, y, rtl_aware } => {
                plain_element(&OffsetElement::new(*x, *y, *rtl_aware))
            }
            Self::FractionalOffset(x, y) => plain_element(&FractionalOffsetElement::new(*x, *y)),
            Self::Alignment(alignment) => plain_element(alignment),
            Self::Fill(axis, fraction) => plain_element(&fill_element(*axis, *fraction)),
            Self::Intrinsic(spec) => plain_element(&intrinsic_element(*spec)),
            Self::Padding(spec) => plain_element(&padding_element(*spec)),
            Self::ClipToBounds => plain_element(&ClipToBoundsElement),
        }
    }

    fn encode(&self, out: &mut [u32; 5]) -> (u32, usize) {
        match self {
            Self::Background(Color(r, g, b, a)) => {
                out[..4].copy_from_slice(&[r.to_bits(), g.to_bits(), b.to_bits(), a.to_bits()]);
                (Tag::Background.code(0), 4)
            }
            Self::Corner(spec) => encode_corner(*spec, out),
            Self::Size(spec) => encode_size(spec, out),
            Self::Weight { weight, fill } => {
                out[0] = weight.to_bits();
                (Tag::Weight.code(u8::from(*fill)), 1)
            }
            Self::Offset { x, y, rtl_aware } => {
                out[0] = x.to_bits();
                out[1] = y.to_bits();
                (Tag::Offset.code(u8::from(*rtl_aware)), 2)
            }
            Self::FractionalOffset(x, y) => {
                out[0] = x.to_bits();
                out[1] = y.to_bits();
                (Tag::FractionalOffset.code(0), 2)
            }
            Self::Alignment(alignment) => {
                alignment.to_words(&mut out[..1]);
                (Tag::Alignment.code(0), 1)
            }
            Self::Fill(axis, fraction) => encode_fill(*axis, *fraction, out),
            Self::Intrinsic(spec) => (Tag::Intrinsic.code(encode_intrinsic(*spec)), 0),
            Self::Padding(spec) => encode_padding(*spec, out),
            Self::ClipToBounds => (Tag::ClipToBounds.code(0), 0),
        }
    }

    #[inline]
    fn decode(tag: Tag, sub: u8, words: &[u32]) -> Self {
        match tag {
            Tag::Background => Self::Background(Color(
                f32::from_bits(words[0]),
                f32::from_bits(words[1]),
                f32::from_bits(words[2]),
                f32::from_bits(words[3]),
            )),
            Tag::Corner => Self::Corner(decode_corner(sub, words)),
            Tag::Size => Self::Size(decode_size(sub, words)),
            Tag::Weight => Self::Weight {
                weight: f32::from_bits(words[0]),
                fill: sub != 0,
            },
            Tag::Offset => Self::Offset {
                x: f32::from_bits(words[0]),
                y: f32::from_bits(words[1]),
                rtl_aware: sub != 0,
            },
            Tag::FractionalOffset => {
                Self::FractionalOffset(f32::from_bits(words[0]), f32::from_bits(words[1]))
            }
            Tag::Alignment => Self::Alignment(AlignmentElement::from_words(words)),
            Tag::FillFull => Self::Fill(decode_fill_axis(sub), 1.0),
            Tag::FillFraction => Self::Fill(decode_fill_axis(sub), f32::from_bits(words[0])),
            Tag::Intrinsic => Self::Intrinsic(decode_intrinsic(sub)),
            Tag::Padding => Self::Padding(decode_padding(sub, words)),
            Tag::ClipToBounds => Self::ClipToBounds,
        }
    }
}

fn corner_element(spec: CornerSpec) -> CornerShapeElement {
    let shape = match spec {
        CornerSpec::Uniform(radius) => RoundedCornerShape::uniform(radius),
        CornerSpec::Shape(shape) => shape,
    };
    CornerShapeElement::new(shape)
}

fn size_to_dyn(spec: &SizeSpec) -> DynModifierElement {
    match spec {
        SizeSpec::Exact(w, h) => plain_element(&SizeElement::new(Some(*w), Some(*h))),
        SizeSpec::Width(w) => plain_element(&SizeElement::new(Some(*w), None)),
        SizeSpec::Height(h) => plain_element(&SizeElement::new(None, Some(*h))),
        SizeSpec::Full(size) => plain_element(size),
    }
}

fn fill_element(axis: FillAxis, fraction: f32) -> FillElement {
    match axis {
        FillAxis::Width => FillElement::width(fraction),
        FillAxis::Height => FillElement::height(fraction),
        FillAxis::Size => FillElement::size(fraction),
    }
}

fn intrinsic_element(spec: IntrinsicSpec) -> IntrinsicSizeElement {
    match spec {
        IntrinsicSpec::Width(size) => IntrinsicSizeElement::width(size),
        IntrinsicSpec::Height(size) => IntrinsicSizeElement::height(size),
    }
}

fn padding_element(spec: PaddingSpec) -> PaddingElement {
    let insets = match spec {
        PaddingSpec::Uniform(all) => EdgeInsets::uniform(all),
        PaddingSpec::Symmetric {
            horizontal,
            vertical,
        } => EdgeInsets::symmetric(horizontal, vertical),
        PaddingSpec::Each(insets) => insets,
    };
    PaddingElement::new(insets)
}

fn encode_corner(spec: CornerSpec, out: &mut [u32; 5]) -> (u32, usize) {
    match spec {
        CornerSpec::Uniform(radius) => {
            out[0] = radius.to_bits();
            (Tag::Corner.code(0), 1)
        }
        CornerSpec::Shape(shape) => {
            let r = shape.radii();
            out[..4].copy_from_slice(&[
                r.top_left.to_bits(),
                r.top_right.to_bits(),
                r.bottom_right.to_bits(),
                r.bottom_left.to_bits(),
            ]);
            (Tag::Corner.code(1), 4)
        }
    }
}

fn decode_corner(sub: u8, words: &[u32]) -> CornerSpec {
    if sub == 0 {
        CornerSpec::Uniform(f32::from_bits(words[0]))
    } else {
        CornerSpec::Shape(RoundedCornerShape::new(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
            f32::from_bits(words[2]),
            f32::from_bits(words[3]),
        ))
    }
}

fn encode_size(spec: &SizeSpec, out: &mut [u32; 5]) -> (u32, usize) {
    match spec {
        SizeSpec::Exact(width, height) => {
            out[0] = width.to_bits();
            out[1] = height.to_bits();
            (Tag::Size.code(0), 2)
        }
        SizeSpec::Width(width) => {
            out[0] = width.to_bits();
            (Tag::Size.code(1), 1)
        }
        SizeSpec::Height(height) => {
            out[0] = height.to_bits();
            (Tag::Size.code(2), 1)
        }
        SizeSpec::Full(size) => {
            size.to_words(out);
            (Tag::Size.code(3), 5)
        }
    }
}

fn decode_size(sub: u8, words: &[u32]) -> SizeSpec {
    match sub {
        0 => SizeSpec::Exact(f32::from_bits(words[0]), f32::from_bits(words[1])),
        1 => SizeSpec::Width(f32::from_bits(words[0])),
        2 => SizeSpec::Height(f32::from_bits(words[0])),
        _ => SizeSpec::Full(SizeElement::from_words(words)),
    }
}

fn encode_fill(axis: FillAxis, fraction: f32, out: &mut [u32; 5]) -> (u32, usize) {
    let sub = match axis {
        FillAxis::Width => 0,
        FillAxis::Height => 1,
        FillAxis::Size => 2,
    };
    if fraction.to_bits() == 1.0f32.to_bits() {
        (Tag::FillFull.code(sub), 0)
    } else {
        out[0] = fraction.to_bits();
        (Tag::FillFraction.code(sub), 1)
    }
}

fn decode_fill_axis(sub: u8) -> FillAxis {
    match sub {
        0 => FillAxis::Width,
        1 => FillAxis::Height,
        _ => FillAxis::Size,
    }
}

fn encode_intrinsic(spec: IntrinsicSpec) -> u8 {
    match spec {
        IntrinsicSpec::Width(IntrinsicSize::Min) => 0,
        IntrinsicSpec::Width(IntrinsicSize::Max) => 1,
        IntrinsicSpec::Height(IntrinsicSize::Min) => 2,
        IntrinsicSpec::Height(IntrinsicSize::Max) => 3,
    }
}

fn decode_intrinsic(sub: u8) -> IntrinsicSpec {
    match sub {
        0 => IntrinsicSpec::Width(IntrinsicSize::Min),
        1 => IntrinsicSpec::Width(IntrinsicSize::Max),
        2 => IntrinsicSpec::Height(IntrinsicSize::Min),
        _ => IntrinsicSpec::Height(IntrinsicSize::Max),
    }
}

fn encode_padding(spec: PaddingSpec, out: &mut [u32; 5]) -> (u32, usize) {
    match spec {
        PaddingSpec::Uniform(all) => {
            out[0] = all.to_bits();
            (Tag::Padding.code(0), 1)
        }
        PaddingSpec::Symmetric {
            horizontal,
            vertical,
        } => {
            out[0] = horizontal.to_bits();
            out[1] = vertical.to_bits();
            (Tag::Padding.code(1), 2)
        }
        PaddingSpec::Each(insets) => {
            out[..4].copy_from_slice(&[
                insets.left.to_bits(),
                insets.top.to_bits(),
                insets.right.to_bits(),
                insets.bottom.to_bits(),
            ]);
            (Tag::Padding.code(2), 4)
        }
    }
}

fn decode_padding(sub: u8, words: &[u32]) -> PaddingSpec {
    match sub {
        0 => PaddingSpec::Uniform(f32::from_bits(words[0])),
        1 => PaddingSpec::Symmetric {
            horizontal: f32::from_bits(words[0]),
            vertical: f32::from_bits(words[1]),
        },
        _ => PaddingSpec::Each(EdgeInsets::from_components(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
            f32::from_bits(words[2]),
            f32::from_bits(words[3]),
        )),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Packed {
    words: [u32; PACKED_WORDS],
    ops: [u8; 3],
    #[expect(dead_code, reason = "niche byte shared by ModifierKind")]
    room: Room,
}

const _: () = assert!(size_of::<Packed>() == 32);

impl Packed {
    #[inline]
    fn meta(self) -> u32 {
        u32::from_le_bytes([self.ops[0], self.ops[1], self.ops[2], 0])
    }

    #[inline]
    fn set_meta(&mut self, meta: u32) {
        let bytes = meta.to_le_bytes();
        self.ops = [bytes[0], bytes[1], bytes[2]];
    }

    #[inline]
    fn word_len(self) -> usize {
        let m = self.meta();
        WORD_LEN[(m & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> OP_BITS) & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> (2 * OP_BITS)) & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> (3 * OP_BITS)) & OP_MASK) as usize] as usize
    }

    #[inline]
    pub(super) fn len(self) -> usize {
        let meta = self.meta();
        if (meta >> (3 * OP_BITS)) & OP_MASK != 0 {
            4
        } else if (meta >> (2 * OP_BITS)) & OP_MASK != 0 {
            3
        } else if (meta >> OP_BITS) & OP_MASK != 0 {
            2
        } else {
            1
        }
    }

    #[inline]
    pub(super) fn single(plain: &Plain) -> Self {
        let mut buf = [0u32; 5];
        let (code, count) = plain.encode(&mut buf);
        let mut words = [0u32; PACKED_WORDS];
        words[..count].copy_from_slice(&buf[..count]);
        let bytes = code.to_le_bytes();
        Self {
            words,
            ops: [bytes[0], bytes[1], bytes[2]],
            room: Room::Zero,
        }
    }

    #[inline]
    pub(super) fn try_push(&mut self, plain: &Plain) -> bool {
        let meta = self.meta();
        let slot = if (meta >> OP_BITS) & OP_MASK == 0 {
            1
        } else if (meta >> (2 * OP_BITS)) & OP_MASK == 0 {
            2
        } else if (meta >> (3 * OP_BITS)) & OP_MASK == 0 {
            3
        } else {
            return false;
        };
        let used = self.word_len();
        let mut buf = [0u32; 5];
        let (code, count) = plain.encode(&mut buf);
        let next_used = used + count;
        if next_used > PACKED_WORDS {
            return false;
        }
        self.words[used..next_used].copy_from_slice(&buf[..count]);
        self.set_meta(meta | (code << (slot * OP_BITS)));
        true
    }

    #[inline]
    pub(super) fn try_join(mut self, other: Self) -> Option<Self> {
        let a_len = self.len();
        let b_len = other.len();
        if a_len + b_len > MAX_OPS {
            return None;
        }
        let a_words = self.word_len();
        let b_words = other.word_len();
        let total_words = a_words + b_words;
        if total_words > PACKED_WORDS {
            return None;
        }
        self.words[a_words..total_words].copy_from_slice(&other.words[..b_words]);
        self.set_meta(self.meta() | (other.meta() << (a_len as u32 * OP_BITS)));
        Some(self)
    }

    #[inline]
    pub(super) fn same_encoding(&self, other: &Self) -> bool {
        self.ops == other.ops && {
            let n = self.word_len();
            self.words[..n] == other.words[..n]
        }
    }

    #[inline]
    pub(super) fn iter(&self) -> PackedIter<'_> {
        PackedIter {
            words: &self.words,
            ops_bits: self.meta(),
            word_offset: 0,
            remaining: self.len(),
        }
    }

    #[inline]
    pub(super) fn unpack_into(&self, dst: &mut ModifierElements) {
        for plain in self.iter() {
            dst.push(plain.to_dyn_element());
        }
    }

    pub(super) fn unpack(&self) -> ModifierElements {
        let mut elements = ModifierElements::new();
        self.unpack_into(&mut elements);
        elements
    }
}

pub(super) struct PackedIter<'a> {
    words: &'a [u32; PACKED_WORDS],
    ops_bits: u32,
    word_offset: usize,
    remaining: usize,
}

impl Iterator for PackedIter<'_> {
    type Item = Plain;

    #[inline]
    fn next(&mut self) -> Option<Plain> {
        if self.remaining == 0 {
            return None;
        }
        let code = (self.ops_bits & OP_MASK) as usize;
        self.ops_bits >>= OP_BITS;
        self.remaining -= 1;
        let tag = TAG_TABLE[code >> SUB_BITS]?;
        let sub = (code & SUB_MASK as usize) as u8;
        let count = WORD_LEN[code] as usize;
        let start = self.word_offset;
        self.word_offset = start + count;
        Some(Plain::decode(tag, sub, &self.words[start..start + count]))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for PackedIter<'_> {}
