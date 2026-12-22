// Placement indexing and alignment line inheritance across measured children.

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::{AlignmentLines, Placement};

use super::ChildList;
use crate::{
    modifier::Point,
    render_state::AppContext,
    thread_state,
    widgets::nodes::{ChildSpanEntry, PartsHandle, PartsSlab, decode_entry},
};

fn placement_position(placement: Option<&Placement>) -> Point {
    placement.map_or_default(|placement| Point {
        x: placement.x,
        y: placement.y,
    })
}

fn with_nonempty_span_lines(
    children: ChildList,
    placement_indices: &mut Vec<usize>,
    read: impl FnOnce(PartsHandle, &[ChildSpanEntry], &PartsSlab, &mut Vec<usize>) -> AlignmentLines,
) -> AlignmentLines {
    let Some(span) = children.span() else {
        return AlignmentLines::default();
    };
    if children.is_empty() {
        return AlignmentLines::default();
    }
    placement_indices.clear();
    let parent_handle = children.parent();
    thread_state::with_state(|state| {
        let pool = state.child_spans.borrow();
        let slab = state.parts_slab.borrow();
        read(parent_handle, pool.entries(span), &slab, placement_indices)
    })
}

pub(in crate::layout) fn inherited_alignment_lines(
    children: ChildList,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    with_nonempty_span_lines(
        children,
        placement_indices,
        |parent_handle, entries, slab, placement_indices| {
            if placements.len() == entries.len() {
                let mut lines = AlignmentLines::default();
                let mut in_order = true;
                for (&pair, placement) in entries.iter().zip(placements) {
                    let Some(child_handle) = decode_entry(pair) else {
                        in_order = false;
                        break;
                    };
                    let Some(child_slot) = slab.live_slot(child_handle) else {
                        in_order = false;
                        break;
                    };
                    let child = &child_slot.parts;
                    let record = child.record();
                    if record.parent() != Some(parent_handle)
                        || placement.node_id != record.child_id()
                    {
                        in_order = false;
                        break;
                    }
                    if record.measured_this_pass()
                        && let Some(child_lines) = child.cache().held_alignment_lines()
                    {
                        lines.merge(child_lines.translated(placement.y));
                    }
                }
                if in_order {
                    return lines;
                }
            }
            inherited_alignment_lines_indexed(
                parent_handle,
                entries,
                slab,
                placements,
                placement_indices,
            )
        },
    )
}

#[cold]
#[inline(never)]
fn inherited_alignment_lines_indexed(
    parent_handle: PartsHandle,
    entries: &[ChildSpanEntry],
    slab: &PartsSlab,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    fill_sorted_placement_indices(placements, placement_indices);
    let mut lines = AlignmentLines::default();
    for (index, &pair) in entries.iter().enumerate() {
        let Some(child_handle) = decode_entry(pair) else {
            continue;
        };
        let Some(child_slot) = slab.live_slot(child_handle) else {
            continue;
        };
        let child = &child_slot.parts;
        let record = child.record();
        if record.parent() != Some(parent_handle) || !record.measured_this_pass() {
            continue;
        }
        if let Some(child_lines) = child.cache().held_alignment_lines() {
            let placement =
                placement_for_child(placements, placement_indices, index, record.child_id());
            lines.merge(child_lines.translated(placement_position(placement).y));
        }
    }
    lines
}

// Leaves `placement_indices` empty when `placements` follow the children
// in their order, which `placement_for_child` then reads by position, and
// otherwise fills it with the placements' positions by child id.
pub(in crate::layout) fn index_placements(
    children: ChildList,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) {
    placement_indices.clear();
    let Some(span) = children.span() else {
        if !placements.is_empty() {
            fill_sorted_placement_indices(placements, placement_indices);
        }
        return;
    };
    let parent_handle = children.parent();
    let in_child_order = thread_state::with_state(|state| {
        let pool = state.child_spans.borrow();
        let slab = state.parts_slab.borrow();
        let entries = pool.entries(span);
        placements.len() == entries.len()
            && placements.iter().zip(entries).all(|(placement, &pair)| {
                decode_entry(pair)
                    .and_then(|handle| slab.live_slot(handle))
                    .is_some_and(|slot| {
                        let record = slot.parts.record();
                        record.parent() == Some(parent_handle)
                            && placement.node_id == record.child_id()
                    })
            })
    });
    if !in_child_order {
        fill_sorted_placement_indices(placements, placement_indices);
    }
}

fn fill_sorted_placement_indices(placements: &[Placement], placement_indices: &mut Vec<usize>) {
    placement_indices.extend(0..placements.len());
    // The sort every caller shares: a sort of its own for these positions
    // costs a 32-bit board 9.6 KB of flash.
    sort_positions(placement_indices, &mut |a, b| {
        (placements[a].node_id, a).cmp(&(placements[b].node_id, b))
    });
}

pub(in crate::layout) fn placement_for_child<'a>(
    placements: &'a [Placement],
    indices: &[usize],
    child_index: usize,
    node_id: NodeId,
) -> Option<&'a Placement> {
    let index = if indices.is_empty() {
        child_index
    } else {
        let first = indices.partition_point(|&index| placements[index].node_id < node_id);
        *indices.get(first)?
    };
    placements
        .get(index)
        .filter(|placement| placement.node_id == node_id)
}

// Places the children the last measure measured and notes in each child's
// record where the measure placed it; skips children that retired or moved
// away during the pass.
pub(in crate::layout) fn place_measured_children(
    parent_id: NodeId,
    children: ChildList,
    context: &AppContext,
    placements: &[Placement],
    placement_indices: &[usize],
) {
    let Some(span) = children.span() else {
        return;
    };
    let parent_handle = children.parent();
    thread_state::with_state(|state| {
        let pool = state.child_spans.borrow();
        let slab = state.parts_slab.borrow();
        if !slab.is_live(parent_handle) {
            return;
        }
        place_children_indexed(
            (parent_id, parent_handle),
            pool.entries(span),
            0,
            (&slab, context),
            (placements, placement_indices),
            None,
        );
    });
}

// Single-pass fusion of `inherited_alignment_lines` and
// `place_measured_children` for policies whose alignment lines are only
// needed after measurement completes: walks `ChildSpanPool` and `PartsSlab`
// once in the common in-order case and falls back to indexed lookup on any
// mismatch or unplaced child.
pub(in crate::layout) fn place_measured_children_with_lines(
    parent_id: NodeId,
    children: ChildList,
    context: &AppContext,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    with_nonempty_span_lines(
        children,
        placement_indices,
        |parent_handle, entries, slab, placement_indices| {
            if !slab.is_live(parent_handle) {
                return AlignmentLines::default();
            }
            let mut lines = AlignmentLines::default();
            if placements.len() == entries.len() {
                for (index, (&pair, placement)) in entries.iter().zip(placements).enumerate() {
                    let Some((child_handle, child_slot)) =
                        decode_entry(pair).and_then(|h| Some((h, slab.live_slot(h)?)))
                    else {
                        return finish_placed_children_indexed(
                            (parent_id, parent_handle),
                            entries,
                            index,
                            (slab, context),
                            (placements, placement_indices),
                            lines,
                        );
                    };
                    let child = &child_slot.parts;
                    let record = child.record();
                    let child_id = record.child_id();
                    if record.parent() != Some(parent_handle) || placement.node_id != child_id {
                        return finish_placed_children_indexed(
                            (parent_id, parent_handle),
                            entries,
                            index,
                            (slab, context),
                            (placements, placement_indices),
                            lines,
                        );
                    }
                    if !record.take_measured_this_pass() {
                        record.clear_in_parent();
                        child.unplace(context);
                        continue;
                    }
                    if let Some(child_lines) = child.cache().held_alignment_lines() {
                        lines.merge(child_lines.translated(placement.y));
                    }
                    let Some(offset) = child.cache().held_offset() else {
                        record.clear_in_parent();
                        continue;
                    };
                    child.place_at(
                        (parent_id, slab),
                        (child_id, child_handle.index()),
                        Point {
                            x: placement.x + offset.x,
                            y: placement.y + offset.y,
                        },
                        placement.z_index,
                        context,
                    );
                    record.mark_in_parent_placed();
                }
                return lines;
            }
            finish_placed_children_indexed(
                (parent_id, parent_handle),
                entries,
                0,
                (slab, context),
                (placements, placement_indices),
                lines,
            )
        },
    )
}

#[cold]
#[inline(never)]
fn finish_placed_children_indexed(
    parent: (NodeId, PartsHandle),
    entries: &[ChildSpanEntry],
    start_index: usize,
    env: (&PartsSlab, &AppContext),
    (placements, placement_indices): (&[Placement], &mut Vec<usize>),
    mut lines: AlignmentLines,
) -> AlignmentLines {
    if !placements.is_empty() {
        fill_sorted_placement_indices(placements, placement_indices);
    }
    place_children_indexed(
        parent,
        entries,
        start_index,
        env,
        (placements, placement_indices),
        Some(&mut lines),
    );
    lines
}

fn place_children_indexed(
    (parent_id, parent_handle): (NodeId, PartsHandle),
    entries: &[ChildSpanEntry],
    start_index: usize,
    (slab, context): (&PartsSlab, &AppContext),
    (placements, placement_indices): (&[Placement], &[usize]),
    mut lines: Option<&mut AlignmentLines>,
) {
    for (index, &pair) in entries.iter().enumerate().skip(start_index) {
        let Some(child_handle) = decode_entry(pair) else {
            continue;
        };
        let Some(child_slot) = slab.live_slot(child_handle) else {
            continue;
        };
        let child = &child_slot.parts;
        let record = child.record();
        if record.parent() != Some(parent_handle) {
            continue;
        }
        if !record.take_measured_this_pass() {
            record.clear_in_parent();
            child.unplace(context);
            continue;
        }
        let child_id = record.child_id();
        let placement = placement_for_child(placements, placement_indices, index, child_id);
        if let Some(lines) = lines.as_deref_mut()
            && let Some(child_lines) = child.cache().held_alignment_lines()
        {
            lines.merge(child_lines.translated(placement_position(placement).y));
        }
        let Some(offset) = child.cache().held_offset() else {
            record.clear_in_parent();
            continue;
        };
        if let Some(placement) = placement {
            let position = Point {
                x: placement.x + offset.x,
                y: placement.y + offset.y,
            };
            child.place_at(
                (parent_id, slab),
                (child_id, child_handle.index()),
                position,
                placement.z_index,
                context,
            );
            record.mark_in_parent_placed();
        } else {
            record.mark_in_parent_origin();
        }
    }
}

// Clears `measured_this_pass` on live children of `children` when a child
// measure errored or the parent's revision changed mid-measure.
pub(in crate::layout) fn clear_measured_this_pass(children: ChildList) {
    let Some(span) = children.span() else {
        return;
    };
    let parent_handle = children.parent();
    thread_state::with_state(|state| {
        let pool = state.child_spans.borrow();
        let slab = state.parts_slab.borrow();
        for &pair in pool.entries(span) {
            if let Some(child_handle) = decode_entry(pair)
                && let Some(child_slot) = slab.live_slot(child_handle)
                && child_slot.parts.record().parent() == Some(parent_handle)
            {
                child_slot.parts.record().set_measured_this_pass(false);
            }
        }
    });
}
