// Fast-path coordinator construction directly from a `Packed` modifier chain
// when the chain starts empty (initial layout), bypassing `SmallVec`,
// `PackedOp::encode_plain`, and indirect `PlainLayoutFns::prepare` dispatch.

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayout, PrepareAt, SlabNode};
use smallvec::SmallVec;

use super::{CoordinatorNodes, DirectLayoutKind, DirectPair, Found};
use crate::{
    modifier::{
        Point,
        packed::{FixedSizeLayout, Packed, PackedOp},
    },
    text_modifier_node::TextSlabHandle,
};

#[inline]
fn encode_words<E: PlainElement>(element: &E, dst: &mut [u32; PLAIN_WORDS_MAX]) {
    element.to_words(&mut dst[..E::WORDS]);
}

#[inline]
fn try_build_fixed_size_nodes(fast: FixedSizeLayout, density: f32) -> Option<CoordinatorNodes> {
    use cranpose_ui_graphics::float::{at_least, is_finite_positive};
    use cranpose_ui_layout::round_to_grid;

    if !is_finite_positive(density) {
        return None;
    }
    let w_px = round_to_grid(fast.width, density);
    let h_px = if fast.height.to_bits() == fast.width.to_bits() {
        w_px
    } else {
        round_to_grid(fast.height, density)
    };
    if !w_px.is_finite() || !h_px.is_finite() {
        return None;
    }
    let (w_px, h_px) = (at_least(w_px, 0.0), at_least(h_px, 0.0));
    match fast.padding {
        None => {
            // Bounds (0b1111) | ENFORCE_INCOMING (1<<4) | PREPARED (1<<5) |
            // FIXED_WIDTH (1<<6) | FIXED_HEIGHT (1<<7).
            const FIXED_SIZE_FLAGS: u32 = 0xFF;
            let (wb, hb) = (w_px.to_bits(), h_px.to_bits());
            Some(CoordinatorNodes::OneDirect {
                index: 0,
                kind: DirectLayoutKind::Size,
                words: [wb, wb, hb, hb, FIXED_SIZE_FLAGS],
            })
        }
        Some((padding_index, pad_h, pad_v)) => {
            let ph_px = round_to_grid(pad_h, density);
            let pv_px = if pad_v.to_bits() == pad_h.to_bits() {
                ph_px
            } else {
                round_to_grid(pad_v, density)
            };
            let pair = DirectPair::try_from_fixed_size_and_padding(
                padding_index.get(),
                (w_px, h_px),
                (ph_px, pv_px),
            )?;
            Some(CoordinatorNodes::TwoDirect(pair))
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(in crate::layout) fn try_build_packed_nodes(
    packed: &Packed,
    at: PrepareAt,
) -> Option<(CoordinatorNodes, Point)> {
    if let Some(fast) = packed.fixed_size_or_padding_layout()
        && let Some(nodes) = try_build_fixed_size_nodes(fast, at.density)
    {
        return Some((nodes, Point::default()));
    }
    try_build_packed_nodes_general(packed, at)
}

#[inline(never)]
fn try_build_packed_nodes_general(
    packed: &Packed,
    at: PrepareAt,
) -> Option<(CoordinatorNodes, Point)> {
    let mut slots: [(u16, DirectLayoutKind, [u32; PLAIN_WORDS_MAX]); 2] = [
        (0, DirectLayoutKind::Unsupported, [0; PLAIN_WORDS_MAX]),
        (0, DirectLayoutKind::Unsupported, [0; PLAIN_WORDS_MAX]),
    ];
    let mut count = 0usize;
    let mut offset = Point::default();
    let mut overflowed = false;

    packed.for_each_layout_op(|index, op| {
        if overflowed {
            return;
        }
        let Ok(index_u16) = u16::try_from(index) else {
            overflowed = true;
            return;
        };
        if count >= 2 {
            overflowed = true;
            return;
        }
        let slot = &mut slots[count];
        slot.0 = index_u16;
        slot.1 = match op {
            PackedOp::Size(el) => {
                encode_words(&el.prepared(at), &mut slot.2);
                DirectLayoutKind::Size
            }
            PackedOp::Padding(el) => {
                encode_words(&el.prepared(at), &mut slot.2);
                DirectLayoutKind::Padding
            }
            PackedOp::Fill(el) => {
                encode_words(&el, &mut slot.2);
                DirectLayoutKind::Fill
            }
            PackedOp::Offset(el) => {
                let delta = el.placed(at);
                offset.x += delta.x;
                offset.y += delta.y;
                encode_words(&el.prepared(at), &mut slot.2);
                DirectLayoutKind::Offset
            }
            PackedOp::FractionalOffset(el) => {
                encode_words(&el, &mut slot.2);
                DirectLayoutKind::FractionalOffset
            }
            PackedOp::Intrinsic(el) => {
                encode_words(&el, &mut slot.2);
                DirectLayoutKind::IntrinsicSize
            }
            _ => {
                overflowed = true;
                return;
            }
        };
        count += 1;
    });

    if overflowed {
        return None;
    }

    let nodes = match count {
        0 => CoordinatorNodes::Empty,
        1 => {
            let (index, kind, words) = slots[0];
            CoordinatorNodes::OneDirect { index, kind, words }
        }
        2 => {
            let (i0, k0, ref w0) = slots[0];
            let (i1, k1, ref w1) = slots[1];
            let pair = DirectPair::try_from_prepared(
                (usize::from(i0), k0, w0),
                (usize::from(i1), k1, w1),
            )?;
            CoordinatorNodes::TwoDirect(pair)
        }
        _ => return None,
    };
    Some((nodes, offset))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(in crate::layout) fn collect_packed_layouts(
    packed: &Packed,
    at: PrepareAt,
    layouts: &mut SmallVec<[(usize, Found<'_>); 8]>,
    offset_total: &mut Point,
) {
    packed.for_each_layout_op(|index, op| {
        let kind = match &op {
            PackedOp::Padding(_) => DirectLayoutKind::Padding,
            PackedOp::Fill(_) => DirectLayoutKind::Fill,
            PackedOp::Size(_) => DirectLayoutKind::Size,
            PackedOp::Offset(offset) => {
                let delta = offset.placed(at);
                offset_total.x += delta.x;
                offset_total.y += delta.y;
                DirectLayoutKind::Offset
            }
            PackedOp::FractionalOffset(_) => DirectLayoutKind::FractionalOffset,
            PackedOp::Intrinsic(_) => DirectLayoutKind::IntrinsicSize,
            _ => return,
        };
        let (fns, words) = op.encode_plain();
        let found = match fns.layout() {
            Some(layout) => Found::Plain(layout, kind, words),
            None => Found::PassThrough,
        };
        layouts.push((index, found));
    });
}

// Syncs `nodes` to a chain's sole slab-backed text modifier node, returning
// `true` when synced.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(in crate::layout) fn sync_single_slab(nodes: &mut CoordinatorNodes, slab: &SlabNode) -> bool {
    if matches!(nodes, CoordinatorNodes::OneTextSlab(prev) if prev.matches_slab(slab)) {
        return true;
    }
    let Some(handle) = TextSlabHandle::from_slab_node(slab) else {
        nodes.clear();
        return false;
    };
    *nodes = CoordinatorNodes::OneTextSlab(handle);
    true
}
