// Compact inline representation of two direct plain layout modifiers
// (`Size`, `Padding`, `Fill`), fitting inside `CoordinatorNodes` (32 B)
// without a heap `Vec<CoordinatorNode>`.

use std::cell::Cell;

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainLayoutFns, PrepareAt};

use super::{CoordinatorNode, DirectLayoutKind, Found, Source};
use crate::{
    modifier::{Point, Size},
    modifier_nodes::{FillElement, PaddingElement, SizeElement},
};

const SIZE_ENFORCE_INCOMING: u32 = 1 << 4;
const SIZE_PREPARED: u32 = 1 << 5;
const SIZE_FIXED_WIDTH: u32 = 1 << 6;
const SIZE_FIXED_HEIGHT: u32 = 1 << 7;
const SIZE_BOUNDS_MASK: u32 = 0b1111;

const KIND_MASK: u8 = 0b0000_0111;
const FLAG_SHIFT: u8 = 3;

const KIND_FIXED_SIZE: u8 = 0;
const KIND_FIXED_WIDTH: u8 = 1;
const KIND_FIXED_HEIGHT: u8 = 2;
const KIND_UNIFORM_PADDING: u8 = 3;
const KIND_SYMMETRIC_PADDING: u8 = 4;
const KIND_FILL: u8 = 5;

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
            DirectLayoutKind::Offset
            | DirectLayoutKind::FractionalOffset
            | DirectLayoutKind::PassThrough
            | DirectLayoutKind::Unsupported => None,
        }
    }

    fn pack_size(prepared: &[u32; PLAIN_WORDS_MAX]) -> Option<Self> {
        let [min_w, max_w, min_h, max_h, flags] = *prepared;
        if flags & SIZE_PREPARED == 0 {
            return None;
        }
        let enforce = u8::from(flags & SIZE_ENFORCE_INCOMING != 0);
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
                meta: KIND_FIXED_SIZE | (enforce << FLAG_SHIFT),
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
                meta: KIND_FIXED_WIDTH | (enforce << FLAG_SHIFT),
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
                meta: KIND_FIXED_HEIGHT | (enforce << FLAG_SHIFT),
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
        Some(Self {
            meta: KIND_FILL | (dir_bits << FLAG_SHIFT),
            words: [fraction, 0],
        })
    }

    #[inline]
    fn kind(self) -> DirectLayoutKind {
        match self.meta & KIND_MASK {
            KIND_FIXED_SIZE | KIND_FIXED_WIDTH | KIND_FIXED_HEIGHT => DirectLayoutKind::Size,
            KIND_UNIFORM_PADDING | KIND_SYMMETRIC_PADDING => DirectLayoutKind::Padding,
            _ => DirectLayoutKind::Fill,
        }
    }

    #[inline]
    fn unpack_words(self) -> (DirectLayoutKind, [u32; PLAIN_WORDS_MAX]) {
        let flag = u32::from(self.meta >> FLAG_SHIFT);
        match self.meta & KIND_MASK {
            KIND_FIXED_SIZE => {
                let [w, h] = self.words;
                let flags = 0b1111
                    | SIZE_PREPARED
                    | SIZE_FIXED_WIDTH
                    | SIZE_FIXED_HEIGHT
                    | ((flag & 1) << 4);
                (DirectLayoutKind::Size, [w, w, h, h, flags])
            }
            KIND_FIXED_WIDTH => {
                let w = self.words[0];
                let flags = 0b0011 | SIZE_PREPARED | SIZE_FIXED_WIDTH | ((flag & 1) << 4);
                (
                    DirectLayoutKind::Size,
                    [w, w, 0.0_f32.to_bits(), f32::INFINITY.to_bits(), flags],
                )
            }
            KIND_FIXED_HEIGHT => {
                let h = self.words[0];
                let flags = 0b1100 | SIZE_PREPARED | SIZE_FIXED_HEIGHT | ((flag & 1) << 4);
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
    values: [u32; 4],
    indices: [u8; 2],
    meta: [u8; 2],
}

const _: () = assert!(
    size_of::<DirectPair>() <= 28,
    "DirectPair stays at most 28 B"
);

impl DirectPair {
    pub(in crate::layout) fn try_from_layouts(
        first: (usize, &Found<'_>),
        second: (usize, &Found<'_>),
        at: PrepareAt,
    ) -> Option<Self> {
        let index0 = u8::try_from(first.0).ok()?;
        let index1 = u8::try_from(second.0).ok()?;
        let half0 = pack_found(first.1, at)?;
        let half1 = pack_found(second.1, at)?;
        Some(Self {
            inner_measured_size: Cell::new(Size::default()),
            values: [
                half0.words[0],
                half0.words[1],
                half1.words[0],
                half1.words[1],
            ],
            indices: [index0, index1],
            meta: [half0.meta, half1.meta],
        })
    }

    #[inline]
    fn half(&self, slot: usize) -> PackedHalf {
        let base = slot * 2;
        PackedHalf {
            meta: self.meta[slot],
            words: [self.values[base], self.values[base + 1]],
        }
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
        self.meta = [half0.meta, half1.meta];
        self.values = [
            half0.words[0],
            half0.words[1],
            half1.words[0],
            half1.words[1],
        ];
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
        for slot in 0..2 {
            let index = u32::from(self.indices[slot]);
            if !changed.checked_shr(index).is_some_and(|rest| rest & 1 == 1) {
                continue;
            }
            let Some((Some(layout), found)) = chain.plain_layout(usize::from(self.indices[slot]))
            else {
                return false;
            };
            let kind = self.half(slot).kind();
            let prepared = layout.prepare(&found, at);
            let Some(packed) = PackedHalf::try_pack(kind, &prepared) else {
                return false;
            };
            self.meta[slot] = packed.meta;
            let base = slot * 2;
            self.values[base] = packed.words[0];
            self.values[base + 1] = packed.words[1];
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

    pub(in crate::layout) fn layout_fns(kind: DirectLayoutKind) -> &'static PlainLayoutFns {
        static SIZE_FNS: PlainLayoutFns = PlainLayoutFns::of::<SizeElement>();
        static PADDING_FNS: PlainLayoutFns = PlainLayoutFns::of::<PaddingElement>();
        static FILL_FNS: PlainLayoutFns = PlainLayoutFns::of::<FillElement>();
        match kind {
            DirectLayoutKind::Size => &SIZE_FNS,
            DirectLayoutKind::Padding => &PADDING_FNS,
            _ => &FILL_FNS,
        }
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
