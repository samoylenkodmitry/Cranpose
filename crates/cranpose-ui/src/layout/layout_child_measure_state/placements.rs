// Placement indexing and alignment line inheritance across measured children.
// Reads directly from the parent's pinned `ChildList` slice with zero
// thread-local lookups or `ChildSpanPool`/`PartsSlab` borrows.

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::{AlignmentLines, Placement};

use super::ChildList;
use crate::{
    modifier::Point,
    render_state::AppContext,
    widgets::nodes::{PartsHandle, PartsRef},
};

fn placement_position(placement: Option<&Placement>) -> Point {
    placement.map_or_default(|placement| Point {
        x: placement.x,
        y: placement.y,
    })
}

pub(in crate::layout) fn inherited_alignment_lines(
    children: ChildList<'_>,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    let bound = children.bound();
    if bound.is_empty() {
        return AlignmentLines::default();
    }
    placement_indices.clear();
    let parent_handle = children.parent();
    if placements.len() == bound.len() {
        let mut lines = AlignmentLines::default();
        let mut in_order = true;
        for (child_ref, placement) in bound.iter().zip(placements) {
            if !child_ref.is_live() {
                in_order = false;
                break;
            }
            let child = child_ref.parts();
            let record = child.record();
            if record.parent() != Some(parent_handle) || placement.node_id != record.child_id() {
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
    inherited_alignment_lines_indexed(parent_handle, bound, placements, placement_indices)
}

#[cold]
#[inline(never)]
fn inherited_alignment_lines_indexed(
    parent_handle: PartsHandle,
    bound: &[PartsRef],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    fill_sorted_placement_indices(placements, placement_indices);
    let mut lines = AlignmentLines::default();
    for (index, child_ref) in bound.iter().enumerate() {
        if !child_ref.is_live() {
            continue;
        }
        let child = child_ref.parts();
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
    children: ChildList<'_>,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) {
    placement_indices.clear();
    let bound = children.bound();
    if bound.is_empty() {
        if !placements.is_empty() {
            fill_sorted_placement_indices(placements, placement_indices);
        }
        return;
    }
    let parent_handle = children.parent();
    let in_child_order = placements.len() == bound.len()
        && placements.iter().zip(bound).all(|(placement, child_ref)| {
            child_ref.is_live() && {
                let record = child_ref.parts().record();
                record.parent() == Some(parent_handle) && placement.node_id == record.child_id()
            }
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
// away during the pass. Caller has already checked that the parent is live.
pub(in crate::layout) fn place_measured_children(
    parent_id: NodeId,
    children: ChildList<'_>,
    context: &AppContext,
    placements: &[Placement],
    placement_indices: &[usize],
) {
    let bound = children.bound();
    if bound.is_empty() {
        return;
    }
    place_children_indexed(
        (parent_id, children.parent()),
        bound,
        0,
        context,
        (placements, placement_indices),
        None,
    );
}

// Single-pass fusion of `inherited_alignment_lines` and
// `place_measured_children` for policies whose alignment lines are only
// needed after measurement completes: walks pinned `PartsRef`s once in the
// common in-order case and falls back to indexed lookup on any mismatch.
pub(in crate::layout) fn place_measured_children_with_lines(
    parent_id: NodeId,
    children: ChildList<'_>,
    context: &AppContext,
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    let bound = children.bound();
    if bound.is_empty() {
        return AlignmentLines::default();
    }
    placement_indices.clear();
    let parent_handle = children.parent();
    let mut lines = AlignmentLines::default();
    if placements.len() == bound.len() {
        for (index, (child_ref, placement)) in bound.iter().zip(placements).enumerate() {
            if !child_ref.is_live() {
                return finish_placed_children_indexed(
                    (parent_id, parent_handle),
                    bound,
                    index,
                    context,
                    (placements, placement_indices),
                    lines,
                );
            }
            let child = child_ref.parts();
            let record = child.record();
            let child_id = record.child_id();
            if record.parent() != Some(parent_handle) || placement.node_id != child_id {
                return finish_placed_children_indexed(
                    (parent_id, parent_handle),
                    bound,
                    index,
                    context,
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
                parent_id,
                (child_id, child_ref.index()),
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
        bound,
        0,
        context,
        (placements, placement_indices),
        lines,
    )
}

#[cold]
#[inline(never)]
fn finish_placed_children_indexed(
    parent: (NodeId, PartsHandle),
    bound: &[PartsRef],
    start_index: usize,
    context: &AppContext,
    (placements, placement_indices): (&[Placement], &mut Vec<usize>),
    mut lines: AlignmentLines,
) -> AlignmentLines {
    if !placements.is_empty() {
        fill_sorted_placement_indices(placements, placement_indices);
    }
    place_children_indexed(
        parent,
        bound,
        start_index,
        context,
        (placements, placement_indices),
        Some(&mut lines),
    );
    lines
}

fn place_children_indexed(
    (parent_id, parent_handle): (NodeId, PartsHandle),
    bound: &[PartsRef],
    start_index: usize,
    context: &AppContext,
    (placements, placement_indices): (&[Placement], &[usize]),
    mut lines: Option<&mut AlignmentLines>,
) {
    for (index, child_ref) in bound.iter().enumerate().skip(start_index) {
        if !child_ref.is_live() {
            continue;
        }
        let child = child_ref.parts();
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
                parent_id,
                (child_id, child_ref.index()),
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
pub(in crate::layout) fn clear_measured_this_pass(children: ChildList<'_>) {
    let parent_handle = children.parent();
    for child_ref in children.bound() {
        if child_ref.is_live() {
            let record = child_ref.parts().record();
            if record.parent() == Some(parent_handle) {
                record.set_measured_this_pass(false);
            }
        }
    }
}
