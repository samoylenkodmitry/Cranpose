// Compact inline representation of two direct plain layout modifiers
// (`Size`, `Padding`, `Fill`, `IntrinsicSize`), fitting inside
// `CoordinatorNodes` (24 B) without a heap allocation.
//
// Two storage encodings share the 8-byte `values: [u32; 2]` payload:
// - Exact mode (up to 2 total `f32` values across both halves, with `fill(1.0)`
//   requiring 0 floats): stores exact `f32` bits with zero precision limits.
// - Q16 mode (3 or 4 values across both halves, e.g. `size(w, h) + padding(p)`):
//   packs up to 4 values as `u16` q16/q15 inside the same 8 bytes.

use std::cell::Cell;

use cranpose_foundation::{PLAIN_WORDS_MAX, PrepareAt};

use super::{CoordinatorNode, DirectLayoutKind, Found, Source};
use crate::modifier::{
    Point, Size,
    coordinator_rect::{decode_inset_q16, encode_inset_q16},
};

// Enforces the incoming constraints and is prepared.
const SIZE_PACKS: u32 = (1 << 4) | (1 << 5);
const SIZE_FIXED_WIDTH: u32 = 1 << 6;
const SIZE_FIXED_HEIGHT: u32 = 1 << 7;
const SIZE_BOUNDS_MASK: u32 = 0b1111;

const KIND_MASK: u8 = 0b0000_0111;
const FLAG_SHIFT: u8 = 3;
const FLAG_MASK: u8 = 0b0001_1000;
const MODE_Q16_BIT: u8 = 1 << 7;

const KIND_FIXED_SIZE: u8 = 0;
const KIND_FIXED_WIDTH: u8 = 1;
const KIND_FIXED_HEIGHT: u8 = 2;
const KIND_UNIFORM_PADDING: u8 = 3;
const KIND_SYMMETRIC_PADDING: u8 = 4;
const KIND_FILL: u8 = 5;
const KIND_FILL_FULL: u8 = 6;
const KIND_INTRINSIC_SIZE: u8 = 7;

const FILL_FRACTION_SCALE: f32 = 32_768.0;

#[inline]
fn encode_fraction_q15(bits: u32) -> Option<u16> {
    if bits == 0 {
        return Some(0);
    }
    if bits == 1.0_f32.to_bits() {
        return Some(32_768);
    }
    if bits >> 31 != 0 {
        return None;
    }
    let exp = (bits >> 23) & 0xff;
    // Exact multiples of 2^-15 in [2^-15, 1.0) have biased exponent 112..=126.
    if !(112..=126).contains(&exp) {
        return None;
    }
    let sig = (bits & 0x7f_ffff) | 0x80_0000;
    let shift = 135 - exp;
    if sig & ((1_u32 << shift) - 1) != 0 {
        return None;
    }
    u16::try_from(sig >> shift).ok()
}

#[inline]
fn decode_fraction_q15(raw: u16) -> u32 {
    (f32::from(raw) / FILL_FRACTION_SCALE).to_bits()
}

#[inline]
fn encode_dim_q16(bits: u32) -> Option<u16> {
    encode_inset_q16(f32::from_bits(bits))
}

#[inline]
fn decode_dim_q16(raw: u16) -> u32 {
    decode_inset_q16(raw).to_bits()
}

#[derive(Clone, Copy)]
struct PackedHalf {
    meta: u8,
    words: [u32; 2],
}

impl PackedHalf {
    fn try_pack(kind: DirectLayoutKind, prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        match kind {
            DirectLayoutKind::Size => Self::pack_size(prepared),
            DirectLayoutKind::Padding => Self::pack_padding(prepared),
            DirectLayoutKind::Fill => Self::pack_fill(prepared),
            DirectLayoutKind::IntrinsicSize => Self::pack_intrinsic(prepared),
            DirectLayoutKind::Offset
            | DirectLayoutKind::FractionalOffset
            | DirectLayoutKind::PassThrough
            | DirectLayoutKind::Unsupported => None,
        }
    }

    fn pack_size(prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        let [min_w, max_w, min_h, max_h, flags] = *prepared;
        // A required size measures through the general walk, which needs the
        // offset of each coordinator.
        if flags & SIZE_PACKS != SIZE_PACKS {
            return None;
        }
        let bounds = flags & SIZE_BOUNDS_MASK;
        let expected_fixed = (flags & (SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT)) != 0;
        if !expected_fixed {
            return None;
        }
        if bounds == 0b1111
            && min_w == max_w
            && min_h == max_h
            && (flags & (SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT))
                == (SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT)
        {
            return Some(Self {
                meta: KIND_FIXED_SIZE,
                words: [min_w, min_h],
            });
        }
        if bounds == 0b0011
            && min_w == max_w
            && min_h == 0.0_f32.to_bits()
            && max_h == f32::INFINITY.to_bits()
            && (flags & (SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT)) == SIZE_FIXED_WIDTH
        {
            return Some(Self {
                meta: KIND_FIXED_WIDTH,
                words: [min_w, 0],
            });
        }
        if bounds == 0b1100
            && min_h == max_h
            && min_w == 0.0_f32.to_bits()
            && max_w == f32::INFINITY.to_bits()
            && (flags & (SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT)) == SIZE_FIXED_HEIGHT
        {
            return Some(Self {
                meta: KIND_FIXED_HEIGHT,
                words: [min_h, 0],
            });
        }
        None
    }

    fn pack_padding(prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        let [left, top, right, bottom, on_device] = *prepared;
        let on_device_bit = u8::from(on_device != 0);
        if left == top && left == right && left == bottom {
            return Some(Self {
                meta: KIND_UNIFORM_PADDING | (on_device_bit << FLAG_SHIFT),
                words: [left, 0],
            });
        }
        if left == right && top == bottom {
            return Some(Self {
                meta: KIND_SYMMETRIC_PADDING | (on_device_bit << FLAG_SHIFT),
                words: [left, top],
            });
        }
        None
    }

    fn pack_fill(prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        let [dir, fraction, ..] = *prepared;
        if dir > 2 {
            return None;
        }
        let dir_bits = u8::try_from(dir).ok()?;
        if fraction == 1.0_f32.to_bits() {
            return Some(Self {
                meta: KIND_FILL_FULL | (dir_bits << FLAG_SHIFT),
                words: [0, 0],
            });
        }
        Some(Self {
            meta: KIND_FILL | (dir_bits << FLAG_SHIFT),
            words: [fraction, 0],
        })
    }

    fn pack_intrinsic(prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        let [axis, size, ..] = *prepared;
        if axis > 1 || size > 1 {
            return None;
        }
        let bits = u8::try_from(axis | (size << 1)).ok()?;
        Some(Self {
            meta: KIND_INTRINSIC_SIZE | (bits << FLAG_SHIFT),
            words: [0, 0],
        })
    }

    #[inline]
    fn float_count(self) -> usize {
        match self.meta & KIND_MASK {
            KIND_FILL_FULL | KIND_INTRINSIC_SIZE => 0,
            KIND_FIXED_WIDTH | KIND_FIXED_HEIGHT | KIND_UNIFORM_PADDING | KIND_FILL => 1,
            _ => 2,
        }
    }

    #[inline]
    fn kind(self) -> DirectLayoutKind {
        match self.meta & KIND_MASK {
            KIND_FIXED_SIZE | KIND_FIXED_WIDTH | KIND_FIXED_HEIGHT => DirectLayoutKind::Size,
            KIND_UNIFORM_PADDING | KIND_SYMMETRIC_PADDING => DirectLayoutKind::Padding,
            KIND_INTRINSIC_SIZE => DirectLayoutKind::IntrinsicSize,
            _ => DirectLayoutKind::Fill,
        }
    }

    fn encode_q16(self) -> Option<u32> {
        let (lo, hi) = match self.meta & KIND_MASK {
            KIND_FILL_FULL | KIND_INTRINSIC_SIZE => (0, 0),
            KIND_FILL => (encode_fraction_q15(self.words[0])?, 0),
            KIND_FIXED_WIDTH | KIND_FIXED_HEIGHT | KIND_UNIFORM_PADDING => {
                (encode_dim_q16(self.words[0])?, 0)
            }
            _ => (
                encode_dim_q16(self.words[0])?,
                encode_dim_q16(self.words[1])?,
            ),
        };
        Some(u32::from(lo) | (u32::from(hi) << 16))
    }

    #[inline]
    fn decode_q16(meta: u8, packed: u32) -> Self {
        let lo = (packed & 0xFFFF) as u16;
        let hi = (packed >> 16) as u16;
        let words = match meta & KIND_MASK {
            KIND_FILL_FULL | KIND_INTRINSIC_SIZE => [0, 0],
            KIND_FILL => [decode_fraction_q15(lo), 0],
            KIND_FIXED_WIDTH | KIND_FIXED_HEIGHT | KIND_UNIFORM_PADDING => [decode_dim_q16(lo), 0],
            _ => [decode_dim_q16(lo), decode_dim_q16(hi)],
        };
        Self { meta, words }
    }

    fn unpack_words(self) -> (DirectLayoutKind, [u32; PLAIN_WORDS_MAX]) {
        let flag = u32::from((self.meta & FLAG_MASK) >> FLAG_SHIFT);
        match self.meta & KIND_MASK {
            KIND_FIXED_SIZE => {
                let [w, h] = self.words;
                let flags = 0b1111 | SIZE_PACKS | SIZE_FIXED_WIDTH | SIZE_FIXED_HEIGHT;
                (DirectLayoutKind::Size, [w, w, h, h, flags])
            }
            KIND_FIXED_WIDTH => {
                let w = self.words[0];
                let flags = 0b0011 | SIZE_PACKS | SIZE_FIXED_WIDTH;
                (
                    DirectLayoutKind::Size,
                    [w, w, 0.0_f32.to_bits(), f32::INFINITY.to_bits(), flags],
                )
            }
            KIND_FIXED_HEIGHT => {
                let h = self.words[0];
                let flags = 0b1100 | SIZE_PACKS | SIZE_FIXED_HEIGHT;
                (
                    DirectLayoutKind::Size,
                    [0.0_f32.to_bits(), f32::INFINITY.to_bits(), h, h, flags],
                )
            }
            KIND_UNIFORM_PADDING => {
                let p = self.words[0];
                (DirectLayoutKind::Padding, [p, p, p, p, flag & 1])
            }
            KIND_SYMMETRIC_PADDING => {
                let [h, v] = self.words;
                (DirectLayoutKind::Padding, [h, v, h, v, flag & 1])
            }
            KIND_FILL_FULL => (
                DirectLayoutKind::Fill,
                [flag & 3, 1.0_f32.to_bits(), 0, 0, 0],
            ),
            KIND_INTRINSIC_SIZE => (
                DirectLayoutKind::IntrinsicSize,
                [flag & 1, (flag >> 1) & 1, 0, 0, 0],
            ),
            _ => (DirectLayoutKind::Fill, [flag & 3, self.words[0], 0, 0, 0]),
        }
    }

    #[inline]
    fn padding_offset(self) -> Point {
        match self.meta & KIND_MASK {
            KIND_UNIFORM_PADDING => {
                let p = f32::from_bits(self.words[0]);
                Point { x: p, y: p }
            }
            KIND_SYMMETRIC_PADDING => Point {
                x: f32::from_bits(self.words[0]),
                y: f32::from_bits(self.words[1]),
            },
            _ => Point::default(),
        }
    }
}

pub(in crate::layout) struct DirectPair {
    // Outermost coordinator (slot 0) measures to the node's own outer size,
    // so only the inner coordinator (slot 1) stores a separate measured size.
    inner_measured_size: Cell<Size>,
    values: [u32; 2],
    indices: [u8; 2],
    // Bit 7 of `meta[0]` selects q16 packed mode (`[u16; 2]` per half);
    // clear selects exact 2-float mode shared sequentially across both halves.
    meta: [u8; 2],
}

const _: () = assert!(
    size_of::<DirectPair>() <= 20,
    "DirectPair stays at most 20 B"
);

impl DirectPair {
    fn encode_halves(half0: PackedHalf, half1: PackedHalf) -> Option<([u32; 2], [u8; 2])> {
        let c0 = half0.float_count();
        let c1 = half1.float_count();
        if c0 + c1 <= 2 {
            let mut values = [0u32; 2];
            for (i, &w) in half0.words[..c0].iter().enumerate() {
                values[i] = w;
            }
            for (i, &w) in half1.words[..c1].iter().enumerate() {
                values[c0 + i] = w;
            }
            return Some((values, [half0.meta, half1.meta]));
        }
        let p0 = half0.encode_q16()?;
        let p1 = half1.encode_q16()?;
        Some(([p0, p1], [half0.meta | MODE_Q16_BIT, half1.meta]))
    }

    fn from_halves(
        index0: usize,
        index1: usize,
        half0: PackedHalf,
        half1: PackedHalf,
    ) -> Option<Self> {
        let index0 = u8::try_from(index0).ok()?;
        let index1 = u8::try_from(index1).ok()?;
        let (values, meta) = Self::encode_halves(half0, half1)?;
        Some(Self {
            inner_measured_size: Cell::new(Size::default()),
            values,
            indices: [index0, index1],
            meta,
        })
    }

    #[inline]
    pub(in crate::layout) fn try_from_fixed_size_and_padding(
        padding_index: u8,
        (width, height): (f32, f32),
        (pad_h, pad_v): (f32, f32),
    ) -> Option<Self> {
        let w_q16 = encode_inset_q16(width)?;
        let h_q16 = if height.to_bits() == width.to_bits() {
            w_q16
        } else {
            encode_inset_q16(height)?
        };
        let p0 = u32::from(w_q16) | (u32::from(h_q16) << 16);
        let ph_q16 = encode_inset_q16(pad_h)?;
        let (p1, meta1) = if pad_h.to_bits() == pad_v.to_bits() {
            (u32::from(ph_q16), KIND_UNIFORM_PADDING | (1 << FLAG_SHIFT))
        } else {
            let pv_q16 = encode_inset_q16(pad_v)?;
            (
                u32::from(ph_q16) | (u32::from(pv_q16) << 16),
                KIND_SYMMETRIC_PADDING | (1 << FLAG_SHIFT),
            )
        };
        Some(Self {
            inner_measured_size: Cell::new(Size::default()),
            values: [p0, p1],
            indices: [0, padding_index],
            meta: [KIND_FIXED_SIZE | MODE_Q16_BIT, meta1],
        })
    }

    pub(in crate::layout) fn try_from_prepared(
        first: (usize, DirectLayoutKind, &[u32; PLAIN_WORDS_MAX]),
        second: (usize, DirectLayoutKind, &[u32; PLAIN_WORDS_MAX]),
    ) -> Option<Self> {
        let half0 = PackedHalf::try_pack(first.1, first.2)?;
        let half1 = PackedHalf::try_pack(second.1, second.2)?;
        Self::from_halves(first.0, second.0, half0, half1)
    }

    pub(in crate::layout) fn try_from_layouts(
        first: (usize, &Found<'_>),
        second: (usize, &Found<'_>),
        at: PrepareAt,
    ) -> Option<Self> {
        let half0 = pack_found(first.1, at)?;
        let half1 = pack_found(second.1, at)?;
        Self::from_halves(first.0, second.0, half0, half1)
    }

    #[inline]
    fn half(&self, slot: usize) -> PackedHalf {
        let meta = self.meta[slot] & !MODE_Q16_BIT;
        if (self.meta[0] & MODE_Q16_BIT) != 0 {
            return PackedHalf::decode_q16(meta, self.values[slot]);
        }
        let offset = if slot == 0 {
            0
        } else {
            PackedHalf {
                meta: self.meta[0] & !MODE_Q16_BIT,
                words: [0, 0],
            }
            .float_count()
        };
        let count = PackedHalf {
            meta,
            words: [0, 0],
        }
        .float_count();
        let mut words = [0u32; 2];
        for (i, slot_word) in words[..count].iter_mut().enumerate() {
            *slot_word = self.values[offset + i];
        }
        PackedHalf { meta, words }
    }

    #[inline]
    pub(in crate::layout) fn modifier_index(&self, slot: usize) -> usize {
        usize::from(self.indices[slot])
    }

    #[inline]
    pub(in crate::layout) fn unpack(
        &self,
        slot: usize,
    ) -> (DirectLayoutKind, [u32; PLAIN_WORDS_MAX]) {
        self.half(slot).unpack_words()
    }

    #[inline]
    pub(in crate::layout) fn inner_measured_size(&self) -> &Cell<Size> {
        &self.inner_measured_size
    }

    // Decodes a `(FixedSize, UniformPadding)` pair directly without unpacking
    // full `PLAIN_WORDS_MAX` element arrays.
    #[inline]
    pub(in crate::layout) fn fixed_size_and_uniform_padding(&self) -> Option<(Size, f32)> {
        if (self.meta[0] & KIND_MASK) != KIND_FIXED_SIZE
            || (self.meta[1] & KIND_MASK) != KIND_UNIFORM_PADDING
        {
            return None;
        }
        let h0 = self.half(0);
        let h1 = self.half(1);
        Some((
            Size {
                width: f32::from_bits(h0.words[0]),
                height: f32::from_bits(h0.words[1]),
            },
            f32::from_bits(h1.words[0]),
        ))
    }

    // Whether coordinator 0 adds zero padding offset and coordinator 1's offset
    // is finite, so `accumulated_offset(0) - accumulated_offset(1) == (0, 0)`.
    #[inline]
    pub(in crate::layout) fn has_zero_outer_offset(&self) -> bool {
        if matches!(
            self.meta[0] & KIND_MASK,
            KIND_UNIFORM_PADDING | KIND_SYMMETRIC_PADDING
        ) {
            return false;
        }
        if (self.meta[0] & MODE_Q16_BIT) != 0 {
            return true;
        }
        if (self.meta[1] & KIND_MASK) == KIND_UNIFORM_PADDING {
            return f32::from_bits(self.half(1).words[0]).is_finite();
        }
        self.has_finite_inner_padding()
    }

    #[cold]
    #[inline(never)]
    fn has_finite_inner_padding(&self) -> bool {
        let inner = self.half(1).padding_offset();
        inner.x.is_finite() && inner.y.is_finite()
    }

    // Accumulated offset of coordinator `slot`: inner coordinator's offset is
    // its own padding, outer's is the sum of both.
    #[inline]
    pub(in crate::layout) fn accumulated_offset(&self, slot: usize) -> Point {
        let inner = self.half(1).padding_offset();
        if slot == 1 {
            inner
        } else {
            let outer = self.half(0).padding_offset();
            Point {
                x: outer.x + inner.x,
                y: outer.y + inner.y,
            }
        }
    }

    pub(in crate::layout) fn takes(
        &mut self,
        first: (usize, &Found<'_>),
        second: (usize, &Found<'_>),
        at: PrepareAt,
    ) -> bool {
        if self.modifier_index(0) != first.0 || self.modifier_index(1) != second.0 {
            return false;
        }
        let (Some(half0), Some(half1)) = (pack_found(first.1, at), pack_found(second.1, at)) else {
            return false;
        };
        if half0.kind() != self.half(0).kind() || half1.kind() != self.half(1).kind() {
            return false;
        }
        let Some((values, meta)) = Self::encode_halves(half0, half1) else {
            return false;
        };
        self.meta = meta;
        self.values = values;
        true
    }

    // Attempts to refresh changed slots in place; returns `false` if a modified
    // element no longer fits the compact representation and must promote.
    pub(in crate::layout) fn try_read_changed(
        &mut self,
        chain: &cranpose_foundation::ModifierNodeChain,
        changed: u64,
        at: PrepareAt,
    ) -> bool {
        let mut halves = [self.half(0), self.half(1)];
        let mut any_changed = false;
        for (slot, half) in halves.iter_mut().enumerate() {
            let index = u32::from(self.indices[slot]);
            if !changed.checked_shr(index).is_some_and(|rest| rest & 1 == 1) {
                continue;
            }
            let Some((Some(layout), found)) = chain.plain_layout(usize::from(self.indices[slot]))
            else {
                return false;
            };
            let kind = half.kind();
            let prepared = layout.prepare(&found, at);
            let Some(packed) = PackedHalf::try_pack(kind, &prepared) else {
                return false;
            };
            *half = packed;
            any_changed = true;
        }
        if any_changed {
            let Some((values, meta)) = Self::encode_halves(halves[0], halves[1]) else {
                return false;
            };
            self.values = values;
            self.meta = meta;
        }
        true
    }

    pub(in crate::layout) fn materialize_nodes(&self) -> [CoordinatorNode; 2] {
        std::array::from_fn(|slot| {
            let (kind, words) = self.unpack(slot);
            let node = CoordinatorNode::new(Source::Direct {
                index: u16::from(self.indices[slot]),
                kind,
                words,
            });
            if slot == 1 {
                node.measured_size.set(self.inner_measured_size.get());
            }
            node.accumulated_offset.set(self.accumulated_offset(slot));
            node
        })
    }

    pub(in crate::layout) fn sync_measured_from(&self, nodes: &[CoordinatorNode; 2]) {
        self.inner_measured_size.set(nodes[1].measured_size.get());
    }
}

fn pack_found(found: &Found<'_>, at: PrepareAt) -> Option<PackedHalf> {
    let Found::Plain(layout, kind, raw_words) = found else {
        return None;
    };
    let prepared = layout.prepare(raw_words, at);
    let packed = PackedHalf::try_pack(*kind, &prepared)?;
    debug_assert_eq!(
        packed.unpack_words().1,
        prepared,
        "DirectPair must round-trip prepared plain words bit-identically"
    );
    Some(packed)
}
