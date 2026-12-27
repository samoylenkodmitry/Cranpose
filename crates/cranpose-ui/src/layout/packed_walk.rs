// Fast-path coordinator construction directly from a `Packed` modifier chain
// when the chain starts empty (initial layout), bypassing `SmallVec`,
// `PackedOp::encode_plain`, and indirect `PlainLayoutFns::prepare` dispatch.

use std::rc::Rc;

use cranpose_foundation::{PLAIN_WORDS_MAX, PlainElement, PlainLayout, PrepareAt, SlabNode};
use smallvec::SmallVec;

use super::{CoordinatorNodes, DirectLayoutKind, DirectPair, Found};
use crate::{
    modifier::{
        Point,
        packed::{Packed, PackedOp},
    },
    text_modifier_node::TextChunk,
};

#[inline]
fn encode_words<E: PlainElement>(element: &E, dst: &mut [u32; PLAIN_WORDS_MAX]) {
    element.to_words(&mut dst[..E::WORDS]);
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(in crate::layout) fn try_build_packed_nodes(
    packed: Packed,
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
    packed: Packed,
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

// Syncs `nodes` to a chain's sole slab-backed modifier node, returning
// `true` when that node implements layout.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(in crate::layout) fn sync_single_slab(nodes: &mut CoordinatorNodes, slab: &SlabNode) -> bool {
    let slot = slab.slot();
    if let Some(text_chunk) = TextChunk::borrow_from_slab(slab) {
        let already_same = matches!(
            nodes,
            CoordinatorNodes::OneTextSlab {
                index: 0,
                slot: prev_slot,
                chunk: prev_chunk,
            } if *prev_slot == slot && std::ptr::eq(Rc::as_ptr(prev_chunk), text_chunk)
        );
        if !already_same && let Some(chunk) = text_chunk.upgrade_rc() {
            chunk.inc_slot_ref(slot);
            *nodes = CoordinatorNodes::OneTextSlab {
                index: 0,
                slot,
                chunk,
            };
        }
        return true;
    }
    if slab.cell().borrow().as_layout_node().is_some() {
        *nodes = CoordinatorNodes::OneNode {
            index: 0,
            node: slab.chunk().promote_to_rc(slot),
        };
        return true;
    }
    nodes.clear();
    false
}
