// Compact inline storage for up to four built-in plain modifier elements in 32 bytes.
//
// Opcodes and packed word offsets stay private to this module; callers build and read
// packed chains through the typed [`Plain`] enum.

use cranpose_foundation::{DynModifierElement, NodeCapabilities, PlainElement, plain_element};
use cranpose_ui_layout::IntrinsicSize;

use super::{Color, EdgeInsets, RoundedCornerShape, elements::ModifierElements};
mod slice_fast;
pub(crate) use slice_fast::{
    FixedSizeLayout, bg_is_full, decode_bg_color, decode_bg_ordinal, decode_bg_radius,
    decode_bg_srgb, has_single_background,
};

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
const SUB_MASK: u8 = (1 << SUB_BITS) - 1;

const _: () = assert!(
    MAX_OPS * OP_BITS as usize <= 24,
    "four packed opcodes must fit in 24 bits"
);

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

const TAG_CAPABILITIES: [NodeCapabilities; 16] = [
    NodeCapabilities::empty(),
    BackgroundElement::CAPABILITIES,
    CornerShapeElement::CAPABILITIES,
    SizeElement::CAPABILITIES,
    WeightElement::CAPABILITIES,
    OffsetElement::CAPABILITIES,
    FractionalOffsetElement::CAPABILITIES,
    AlignmentElement::CAPABILITIES,
    FillElement::CAPABILITIES,
    FillElement::CAPABILITIES,
    IntrinsicSizeElement::CAPABILITIES,
    PaddingElement::CAPABILITIES,
    ClipToBoundsElement::CAPABILITIES,
    NodeCapabilities::empty(),
    NodeCapabilities::empty(),
    NodeCapabilities::empty(),
];

#[derive(Clone, Copy)]
#[repr(u8)]
enum BackgroundEncoding {
    Srgb8 = 0,
    Full = 1,
}

impl BackgroundEncoding {
    const fn from_sub(sub: u8) -> Self {
        match sub {
            0 => Self::Srgb8,
            _ => Self::Full,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PackedColor {
    Srgb8([u8; 4]),
    Full(Color),
}

const U8_CHANNEL_BITS: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = (i as f32 / 255.0).to_bits();
        i += 1;
    }
    table
};

const fn max_u32(a: u32, b: u32) -> u32 {
    if a > b { a } else { b }
}

impl PackedColor {
    #[inline]
    pub(crate) const fn from_color(color: Color) -> Self {
        let Color(r, g, b, a) = color;
        let (r_bits, g_bits, b_bits, a_bits) = (r.to_bits(), g.to_bits(), b.to_bits(), a.to_bits());
        let max_bits = max_u32(max_u32(r_bits, g_bits), max_u32(b_bits, a_bits));
        if max_bits > 1.0_f32.to_bits() {
            return Self::Full(color);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "each channel is finite and in +0.0..=1.0, so channel * 255.0 + 0.5 lies in 0.5..=255.5"
        )]
        let (rb, gb, bb, ab) = (
            (r * 255.0 + 0.5) as u8,
            (g * 255.0 + 0.5) as u8,
            (b * 255.0 + 0.5) as u8,
            (a * 255.0 + 0.5) as u8,
        );
        if ((U8_CHANNEL_BITS[rb as usize] ^ r_bits)
            | (U8_CHANNEL_BITS[gb as usize] ^ g_bits)
            | (U8_CHANNEL_BITS[bb as usize] ^ b_bits)
            | (U8_CHANNEL_BITS[ab as usize] ^ a_bits))
            == 0
        {
            Self::Srgb8([rb, gb, bb, ab])
        } else {
            Self::Full(color)
        }
    }
}

impl Tag {
    const fn code(self, sub: u8) -> u32 {
        ((self as u32) << SUB_BITS) | ((sub & SUB_MASK) as u32)
    }

    const fn words(self, sub: u8) -> u8 {
        match self {
            Self::Background => match BackgroundEncoding::from_sub(sub) {
                BackgroundEncoding::Srgb8 => 1,
                BackgroundEncoding::Full => 4,
            },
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
    let mut code = 0u8;
    while code < 64 {
        if let Some(tag) = TAG_TABLE[(code >> SUB_BITS) as usize] {
            let w = tag.words(code & SUB_MASK);
            assert!(
                w as usize <= PACKED_WORDS,
                "packed element word count must fit in 7 words"
            );
            table[code as usize] = w;
        }
        code += 1;
    }
    table
};

const _: () = {
    assert!(SizeElement::WORDS == 5, "SizeElement must fit in 5 words");
    assert!(
        AlignmentElement::WORDS == 1,
        "AlignmentElement must fit in 1 word"
    );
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
    pub(super) const fn encode(&self, out: &mut [u32; 5]) -> (u32, usize) {
        match self {
            Self::Background(color) => encode_background(*color, out),
            Self::Corner(spec) => encode_corner(*spec, out),
            Self::Size(spec) => encode_size(spec, out),
            Self::Weight { weight, fill } => {
                out[0] = weight.to_bits();
                (Tag::Weight.code(if *fill { 1 } else { 0 }), 1)
            }
            Self::Offset { x, y, rtl_aware } => {
                out[0] = x.to_bits();
                out[1] = y.to_bits();
                (Tag::Offset.code(if *rtl_aware { 1 } else { 0 }), 2)
            }
            Self::FractionalOffset(x, y) => {
                out[0] = x.to_bits();
                out[1] = y.to_bits();
                (Tag::FractionalOffset.code(0), 2)
            }
            Self::Alignment(alignment) => {
                out[0] = alignment.const_word();
                (Tag::Alignment.code(0), 1)
            }
            Self::Fill(axis, fraction) => encode_fill(*axis, *fraction, out),
            Self::Intrinsic(spec) => (Tag::Intrinsic.code(encode_intrinsic(*spec)), 0),
            Self::Padding(spec) => encode_padding(*spec, out),
            Self::ClipToBounds => (Tag::ClipToBounds.code(0), 0),
        }
    }
}

fn decode_element(tag: Tag, sub: u8, words: &[u32; 5]) -> DynModifierElement {
    match tag {
        Tag::Background => plain_element(&decode_background_element(sub, words)),
        Tag::Corner => plain_element(&decode_corner_element(sub, words)),
        Tag::Size => plain_element(&decode_size_element(sub, words)),
        Tag::Weight => plain_element(&WeightElement::new(f32::from_bits(words[0]), sub != 0)),
        Tag::Offset => plain_element(&OffsetElement::new(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
            sub != 0,
        )),
        Tag::FractionalOffset => plain_element(&FractionalOffsetElement::new(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
        )),
        Tag::Alignment => plain_element(&AlignmentElement::from_words(words)),
        Tag::FillFull | Tag::FillFraction => {
            let fraction = if matches!(tag, Tag::FillFull) {
                1.0
            } else {
                f32::from_bits(words[0])
            };
            plain_element(&decode_fill_element(sub, fraction))
        }
        Tag::Intrinsic => plain_element(&decode_intrinsic_element(sub)),
        Tag::Padding => plain_element(&decode_padding_element(sub, words)),
        Tag::ClipToBounds => plain_element(&ClipToBoundsElement),
    }
}

fn decode_background_element(sub: u8, words: &[u32; 5]) -> BackgroundElement {
    let color = match BackgroundEncoding::from_sub(sub) {
        BackgroundEncoding::Srgb8 => {
            let [r, g, b, a] = words[0].to_le_bytes();
            Color::from_rgba_u8(r, g, b, a)
        }
        BackgroundEncoding::Full => Color(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
            f32::from_bits(words[2]),
            f32::from_bits(words[3]),
        ),
    };
    BackgroundElement::new(color)
}

fn decode_corner_element(sub: u8, words: &[u32; 5]) -> CornerShapeElement {
    let w0 = f32::from_bits(words[0]);
    let shape = if sub == 0 {
        RoundedCornerShape::new(w0, w0, w0, w0)
    } else {
        RoundedCornerShape::new(
            w0,
            f32::from_bits(words[1]),
            f32::from_bits(words[2]),
            f32::from_bits(words[3]),
        )
    };
    CornerShapeElement::new(shape)
}

fn decode_size_element(sub: u8, words: &[u32; 5]) -> SizeElement {
    if sub >= 3 {
        return SizeElement::from_words(words);
    }
    let w0 = f32::from_bits(words[0]);
    let (width, height) = match sub {
        0 => (Some(w0), Some(f32::from_bits(words[1]))),
        1 => (Some(w0), None),
        _ => (None, Some(w0)),
    };
    SizeElement::new(width, height)
}

fn decode_fill_element(sub: u8, fraction: f32) -> FillElement {
    match sub {
        0 => FillElement::width(fraction),
        1 => FillElement::height(fraction),
        _ => FillElement::size(fraction),
    }
}

fn decode_intrinsic_element(sub: u8) -> IntrinsicSizeElement {
    match sub {
        0 => IntrinsicSizeElement::width(IntrinsicSize::Min),
        1 => IntrinsicSizeElement::width(IntrinsicSize::Max),
        2 => IntrinsicSizeElement::height(IntrinsicSize::Min),
        _ => IntrinsicSizeElement::height(IntrinsicSize::Max),
    }
}

fn decode_padding_element(sub: u8, words: &[u32; 5]) -> PaddingElement {
    let w0 = f32::from_bits(words[0]);
    let (left, top, right, bottom) = match sub {
        0 => (w0, w0, w0, w0),
        1 => {
            let v = f32::from_bits(words[1]);
            (w0, v, w0, v)
        }
        _ => (
            w0,
            f32::from_bits(words[1]),
            f32::from_bits(words[2]),
            f32::from_bits(words[3]),
        ),
    };
    PaddingElement::new(EdgeInsets::from_components(left, top, right, bottom))
}

const fn encode_background(color: Color, out: &mut [u32; 5]) -> (u32, usize) {
    match PackedColor::from_color(color) {
        PackedColor::Srgb8(bytes) => {
            out[0] = u32::from_le_bytes(bytes);
            (Tag::Background.code(BackgroundEncoding::Srgb8 as u8), 1)
        }
        PackedColor::Full(Color(r, g, b, a)) => {
            out[0] = r.to_bits();
            out[1] = g.to_bits();
            out[2] = b.to_bits();
            out[3] = a.to_bits();
            (Tag::Background.code(BackgroundEncoding::Full as u8), 4)
        }
    }
}

const fn encode_corner(spec: CornerSpec, out: &mut [u32; 5]) -> (u32, usize) {
    match spec {
        CornerSpec::Uniform(radius) => {
            out[0] = radius.to_bits();
            (Tag::Corner.code(0), 1)
        }
        CornerSpec::Shape(shape) => {
            let r = shape.radii();
            out[0] = r.top_left.to_bits();
            out[1] = r.top_right.to_bits();
            out[2] = r.bottom_right.to_bits();
            out[3] = r.bottom_left.to_bits();
            (Tag::Corner.code(1), 4)
        }
    }
}

const fn encode_size(spec: &SizeSpec, out: &mut [u32; 5]) -> (u32, usize) {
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
            *out = size.const_words();
            (Tag::Size.code(3), 5)
        }
    }
}

const fn encode_fill(axis: FillAxis, fraction: f32, out: &mut [u32; 5]) -> (u32, usize) {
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

const fn encode_intrinsic(spec: IntrinsicSpec) -> u8 {
    match spec {
        IntrinsicSpec::Width(IntrinsicSize::Min) => 0,
        IntrinsicSpec::Width(IntrinsicSize::Max) => 1,
        IntrinsicSpec::Height(IntrinsicSize::Min) => 2,
        IntrinsicSpec::Height(IntrinsicSize::Max) => 3,
    }
}

const fn encode_padding(spec: PaddingSpec, out: &mut [u32; 5]) -> (u32, usize) {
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
            out[0] = insets.left.to_bits();
            out[1] = insets.top.to_bits();
            out[2] = insets.right.to_bits();
            out[3] = insets.bottom.to_bits();
            (Tag::Padding.code(2), 4)
        }
    }
}

pub(crate) enum PackedSliceOp {
    Background(Color),
    Corner(RoundedCornerShape),
    ClipToBounds,
    Padding(EdgeInsets),
    OtherLayout,
}

#[derive(Clone)]
pub(crate) enum PackedOp {
    Background(Color),
    Corner(RoundedCornerShape),
    Size(SizeElement),
    Weight(WeightElement),
    Offset(OffsetElement),
    FractionalOffset(FractionalOffsetElement),
    Alignment(AlignmentElement),
    Fill(FillElement),
    Intrinsic(IntrinsicSizeElement),
    Padding(PaddingElement),
    ClipToBounds,
}

#[inline]
fn decode_op(tag: Tag, sub: u8, words: &[u32; 5]) -> PackedOp {
    match tag {
        Tag::Background => PackedOp::Background(decode_background_element(sub, words).color()),
        Tag::Corner => PackedOp::Corner(decode_corner_element(sub, words).shape()),
        Tag::Size => PackedOp::Size(decode_size_element(sub, words)),
        Tag::Weight => PackedOp::Weight(WeightElement::new(f32::from_bits(words[0]), sub != 0)),
        Tag::Offset => PackedOp::Offset(OffsetElement::new(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
            sub != 0,
        )),
        Tag::FractionalOffset => PackedOp::FractionalOffset(FractionalOffsetElement::new(
            f32::from_bits(words[0]),
            f32::from_bits(words[1]),
        )),
        Tag::Alignment => PackedOp::Alignment(AlignmentElement::from_words(words)),
        Tag::FillFull | Tag::FillFraction => {
            let fraction = if matches!(tag, Tag::FillFull) {
                1.0
            } else {
                f32::from_bits(words[0])
            };
            PackedOp::Fill(decode_fill_element(sub, fraction))
        }
        Tag::Intrinsic => PackedOp::Intrinsic(decode_intrinsic_element(sub)),
        Tag::Padding => PackedOp::Padding(decode_padding_element(sub, words)),
        Tag::ClipToBounds => PackedOp::ClipToBounds,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Packed {
    words: [u32; PACKED_WORDS],
    ops: [u8; 3],
    #[expect(dead_code, reason = "niche byte shared by ModifierKind")]
    room: Room,
}

const _: () = assert!(size_of::<Packed>() == 32, "Packed must stay 32 bytes");

// Runtime word copy with fixed arms for common plain element sizes (1, 2, 4, 5)
// so LLVM keeps writes in registers instead of emitting a variable-length `memcpy`.
#[inline]
fn write_words(dst: &mut [u32; PACKED_WORDS], at: usize, src: &[u32], count: usize) {
    let Some(dst) = dst.get_mut(at..at + count) else {
        return;
    };
    let Some(src) = src.get(..count) else {
        return;
    };
    match (dst, src) {
        ([], []) => {}
        ([d0], [s0]) => *d0 = *s0,
        ([d0, d1], [s0, s1]) => {
            *d0 = *s0;
            *d1 = *s1;
        }
        ([d0, d1, d2, d3], [s0, s1, s2, s3]) => {
            *d0 = *s0;
            *d1 = *s1;
            *d2 = *s2;
            *d3 = *s3;
        }
        ([d0, d1, d2, d3, d4], [s0, s1, s2, s3, s4]) => {
            *d0 = *s0;
            *d1 = *s1;
            *d2 = *s2;
            *d3 = *s3;
            *d4 = *s4;
        }
        (dst, src) => {
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
        }
    }
}

impl Packed {
    #[inline]
    const fn meta(self) -> u32 {
        u32::from_le_bytes([self.ops[0], self.ops[1], self.ops[2], 0])
    }

    #[inline]
    const fn set_meta(&mut self, meta: u32) {
        let bytes = meta.to_le_bytes();
        self.ops = [bytes[0], bytes[1], bytes[2]];
    }

    #[inline]
    const fn word_len(self) -> usize {
        let m = self.meta();
        WORD_LEN[(m & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> OP_BITS) & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> (2 * OP_BITS)) & OP_MASK) as usize] as usize
            + WORD_LEN[((m >> (3 * OP_BITS)) & OP_MASK) as usize] as usize
    }

    #[inline]
    const fn len_u32(self) -> u32 {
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
    pub(crate) const fn len(self) -> usize {
        self.len_u32() as usize
    }

    #[inline]
    pub(crate) fn to_chain_words(self) -> [u32; 8] {
        let ops_bits = u32::from_le_bytes([self.ops[0], self.ops[1], self.ops[2], 0]);
        let bg_tag = slice_fast::single_bg_tag_for_packed(&self.words, ops_bits);
        [
            self.words[0],
            self.words[1],
            self.words[2],
            self.words[3],
            self.words[4],
            self.words[5],
            self.words[6],
            ops_bits | (u32::from(bg_tag) << 24),
        ]
    }

    #[inline]
    pub(crate) const fn from_chain_words(raw: [u32; 8]) -> Self {
        let ops = raw[7].to_le_bytes();
        Self {
            words: [raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6]],
            ops: [ops[0], ops[1], ops[2]],
            room: Room::Zero,
        }
    }

    pub(super) const CODE_BACKGROUND_SRGB8: u32 =
        Tag::Background.code(BackgroundEncoding::Srgb8 as u8);
    pub(super) const CODE_CORNER_UNIFORM: u32 = Tag::Corner.code(0);
    pub(super) const CODE_SIZE_EXACT: u32 = Tag::Size.code(0);
    pub(super) const CODE_SIZE_WIDTH: u32 = Tag::Size.code(1);
    pub(super) const CODE_SIZE_HEIGHT: u32 = Tag::Size.code(2);
    pub(super) const CODE_PADDING_UNIFORM: u32 = Tag::Padding.code(0);
    pub(super) const CODE_PADDING_SYMMETRIC: u32 = Tag::Padding.code(1);
    pub(super) const CODE_FILL_WIDTH_FULL: u32 = Tag::FillFull.code(0);
    pub(super) const CODE_FILL_HEIGHT_FULL: u32 = Tag::FillFull.code(1);
    pub(super) const CODE_FILL_SIZE_FULL: u32 = Tag::FillFull.code(2);
    pub(super) const CODE_CLIP_TO_BOUNDS: u32 = Tag::ClipToBounds.code(0);

    #[inline]
    pub(super) const fn from_small_words<const N: usize>(code: u32, small: [u32; N]) -> Self {
        let mut words = [0u32; PACKED_WORDS];
        let mut i = 0;
        while i < N && i < PACKED_WORDS {
            words[i] = small[i];
            i += 1;
        }
        let bytes = code.to_le_bytes();
        Self {
            words,
            ops: [bytes[0], bytes[1], bytes[2]],
            room: Room::Zero,
        }
    }

    #[inline]
    pub(super) const fn from_raw(code: u32, buf: &[u32; 5]) -> Self {
        Self::from_small_words(code, *buf)
    }

    #[inline]
    const fn next_slot_and_words(meta: u32) -> Option<(u32, usize)> {
        let u0 = WORD_LEN[(meta & OP_MASK) as usize] as usize;
        let s1 = (meta >> OP_BITS) & OP_MASK;
        if s1 == 0 {
            return Some((1, u0));
        }
        let u1 = u0 + WORD_LEN[s1 as usize] as usize;
        let s2 = (meta >> (2 * OP_BITS)) & OP_MASK;
        if s2 == 0 {
            return Some((2, u1));
        }
        let u2 = u1 + WORD_LEN[s2 as usize] as usize;
        if ((meta >> (3 * OP_BITS)) & OP_MASK) == 0 {
            return Some((3, u2));
        }
        None
    }

    #[inline]
    pub(super) fn try_push_small<const N: usize>(&mut self, code: u32, small: [u32; N]) -> bool {
        let meta = self.meta();
        let Some((slot, used)) = Self::next_slot_and_words(meta) else {
            return false;
        };
        if used + N > PACKED_WORDS {
            return false;
        }
        for (offset, word) in small.into_iter().enumerate() {
            self.words[used + offset] = word;
        }
        self.set_meta(meta | (code << (slot * OP_BITS)));
        true
    }

    #[inline]
    const fn try_push_raw(&mut self, code: u32, buf: &[u32; 5], count: usize) -> bool {
        let meta = self.meta();
        let Some((slot, used)) = Self::next_slot_and_words(meta) else {
            return false;
        };
        if used + count > PACKED_WORDS {
            return false;
        }
        let mut i = 0;
        while i < count && i < 5 && used + i < PACKED_WORDS {
            self.words[used + i] = buf[i];
            i += 1;
        }
        self.set_meta(meta | (code << (slot * OP_BITS)));
        true
    }

    pub(super) fn try_push_encoded(&mut self, code: u32, buf: &[u32; 5], count: usize) -> bool {
        let meta = self.meta();
        let Some((slot, used)) = Self::next_slot_and_words(meta) else {
            return false;
        };
        if used + count > PACKED_WORDS {
            return false;
        }
        write_words(&mut self.words, used, buf, count);
        self.set_meta(meta | (code << (slot * OP_BITS)));
        true
    }

    #[inline]
    pub(super) const fn single(plain: &Plain) -> Self {
        let mut buf = [0u32; 5];
        let (code, _) = plain.encode(&mut buf);
        Self::from_raw(code, &buf)
    }

    #[inline]
    pub(super) const fn try_push(&mut self, plain: &Plain) -> bool {
        let mut buf = [0u32; 5];
        let (code, count) = plain.encode(&mut buf);
        self.try_push_raw(code, &buf, count)
    }

    #[inline]
    pub(super) fn try_join(mut self, other: Self) -> Option<Self> {
        let a_len = self.len_u32();
        let b_len = other.len_u32();
        if (a_len + b_len) as usize > MAX_OPS {
            return None;
        }
        let a_words = self.word_len();
        let b_words = other.word_len();
        if a_words + b_words > PACKED_WORDS {
            return None;
        }
        write_words(&mut self.words, a_words, &other.words, b_words);
        self.set_meta(self.meta() | (other.meta() << (a_len * OP_BITS)));
        Some(self)
    }

    #[inline]
    pub(crate) fn same_encoding(&self, other: &Self) -> bool {
        self.ops == other.ops && self.words == other.words
    }

    #[inline]
    fn load_words(words: &[u32]) -> [u32; 5] {
        // Fixed arms keep the 0..5 word loads in registers instead of emitting `memcpy`.
        match words {
            [] => [0; 5],
            [w0] => [*w0, 0, 0, 0, 0],
            [w0, w1] => [*w0, *w1, 0, 0, 0],
            [w0, w1, w2, w3] => [*w0, *w1, *w2, *w3, 0],
            [w0, w1, w2, w3, w4, ..] => [*w0, *w1, *w2, *w3, *w4],
            _ => [0; 5],
        }
    }

    #[inline]
    fn for_each_tag_slice(&self, mut f: impl FnMut(usize, Tag, u8, &[u32])) {
        let mut ops_bits = self.meta();
        let mut word_offset = 0;
        let mut index = 0;
        while ops_bits != 0 {
            let code = (ops_bits & OP_MASK) as usize;
            ops_bits >>= OP_BITS;
            let Some(tag) = TAG_TABLE[code >> SUB_BITS] else {
                break;
            };
            let sub = u8::try_from(code & usize::from(SUB_MASK)).unwrap_or(0);
            let count = WORD_LEN[code] as usize;
            let Some(words) = self.words.get(word_offset..word_offset + count) else {
                break;
            };
            word_offset += count;
            f(index, tag, sub, words);
            index += 1;
        }
    }

    #[inline]
    fn for_each_raw(&self, mut f: impl FnMut(usize, Tag, u8, &[u32; 5])) {
        self.for_each_tag_slice(|index, tag, sub, words| {
            let buf = Self::load_words(words);
            f(index, tag, sub, &buf);
        });
    }

    #[inline]
    pub(crate) const fn capabilities_of_meta(meta: u32) -> NodeCapabilities {
        TAG_CAPABILITIES[((meta & OP_MASK) >> SUB_BITS) as usize]
            .union(TAG_CAPABILITIES[(((meta >> OP_BITS) & OP_MASK) >> SUB_BITS) as usize])
            .union(TAG_CAPABILITIES[(((meta >> (2 * OP_BITS)) & OP_MASK) >> SUB_BITS) as usize])
            .union(TAG_CAPABILITIES[(((meta >> (3 * OP_BITS)) & OP_MASK) >> SUB_BITS) as usize])
    }

    const OP_SHIFTS: [u32; MAX_OPS] = [0, OP_BITS, 2 * OP_BITS, 3 * OP_BITS];

    #[inline]
    pub(crate) const fn entry_capabilities_of_meta(meta: u32, index: usize) -> NodeCapabilities {
        if index >= MAX_OPS {
            return NodeCapabilities::empty();
        }
        let code = (meta >> Self::OP_SHIFTS[index]) & OP_MASK;
        TAG_CAPABILITIES[(code >> SUB_BITS) as usize]
    }

    #[inline]
    pub(crate) const fn aggregate_from_meta(meta: u32, index: usize) -> NodeCapabilities {
        if index >= MAX_OPS {
            return NodeCapabilities::empty();
        }
        Self::capabilities_of_meta(meta >> Self::OP_SHIFTS[index])
    }

    #[inline]
    pub(crate) fn for_each_op(&self, mut f: impl FnMut(usize, PackedOp)) {
        self.for_each_raw(|index, tag, sub, buf| f(index, decode_op(tag, sub, buf)));
    }

    #[inline]
    pub(crate) fn for_each_slice_op(&self, mut f: impl FnMut(usize, PackedSliceOp)) {
        self.for_each_tag_slice(|index, tag, sub, words| match tag {
            Tag::Background => {
                let buf = Self::load_words(words);
                f(
                    index,
                    PackedSliceOp::Background(decode_background_element(sub, &buf).color()),
                );
            }
            Tag::Corner => {
                let buf = Self::load_words(words);
                f(
                    index,
                    PackedSliceOp::Corner(decode_corner_element(sub, &buf).shape()),
                );
            }
            Tag::ClipToBounds => f(index, PackedSliceOp::ClipToBounds),
            Tag::Padding => {
                let buf = Self::load_words(words);
                f(
                    index,
                    PackedSliceOp::Padding(decode_padding_element(sub, &buf).padding()),
                );
            }
            Tag::Size
            | Tag::Offset
            | Tag::FractionalOffset
            | Tag::FillFull
            | Tag::FillFraction
            | Tag::Intrinsic => f(index, PackedSliceOp::OtherLayout),
            Tag::Weight | Tag::Alignment => {}
        });
    }

    #[inline]
    pub(crate) fn fixed_size_or_padding_layout(&self) -> Option<FixedSizeLayout> {
        slice_fast::fixed_size_or_padding_layout(&self.words, self.meta())
    }

    #[inline]
    pub(crate) fn for_each_layout_op(&self, mut f: impl FnMut(usize, PackedOp)) {
        self.for_each_tag_slice(|index, tag, sub, words| match tag {
            Tag::Background | Tag::Corner | Tag::Weight | Tag::Alignment | Tag::ClipToBounds => {}
            Tag::Size
            | Tag::Offset
            | Tag::FractionalOffset
            | Tag::FillFull
            | Tag::FillFraction
            | Tag::Intrinsic
            | Tag::Padding => {
                let buf = Self::load_words(words);
                f(index, decode_op(tag, sub, &buf));
            }
        });
    }

    #[inline]
    pub(crate) fn decode_all(&self) -> ([Option<PackedOp>; MAX_OPS], usize) {
        let mut ops = [const { None }; MAX_OPS];
        let mut count = 0;
        self.for_each_op(|index, op| {
            if index < MAX_OPS {
                ops[index] = Some(op);
                count = index + 1;
            }
        });
        (ops, count)
    }

    #[inline]
    pub(crate) fn op_at(&self, target: usize) -> Option<PackedOp> {
        let mut ops_bits = self.meta();
        let mut word_offset = 0;
        let mut index = 0;
        while ops_bits != 0 {
            let code = (ops_bits & OP_MASK) as usize;
            ops_bits >>= OP_BITS;
            let tag = TAG_TABLE[code >> SUB_BITS]?;
            let count = WORD_LEN[code] as usize;
            let words = self.words.get(word_offset..word_offset + count)?;
            if index == target {
                let sub = u8::try_from(code & usize::from(SUB_MASK)).unwrap_or(0);
                let buf = Self::load_words(words);
                return Some(decode_op(tag, sub, &buf));
            }
            word_offset += count;
            index += 1;
        }
        None
    }

    #[inline(never)]
    pub(super) fn unpack_into(&self, dst: &mut ModifierElements) {
        self.for_each_raw(|_, tag, sub, buf| dst.push(decode_element(tag, sub, buf)));
    }
}
