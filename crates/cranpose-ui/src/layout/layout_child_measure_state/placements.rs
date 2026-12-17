// Placement indexing and alignment line inheritance across measured children.

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::{AlignmentLines, Placement};

use super::super::layout_child_measurable::LayoutChildMeasurable;
use crate::modifier::Point;

fn placement_position(placement: Option<&Placement>) -> Point {
    placement.map_or_default(|placement| Point {
        x: placement.x,
        y: placement.y,
    })
}

pub(in crate::layout) fn inherited_alignment_lines(
    child_states: &[LayoutChildMeasurable],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    if child_states.is_empty() {
        return AlignmentLines::default();
    }
    placement_indices.clear();
    if placements.len() == child_states.len() {
        let mut lines = AlignmentLines::default();
        let mut in_order = true;
        for (child, placement) in child_states.iter().zip(placements) {
            let record = child.record();
            if placement.node_id != record.child_id() {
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
    inherited_alignment_lines_indexed(child_states, placements, placement_indices)
}

#[cold]
#[inline(never)]
fn inherited_alignment_lines_indexed(
    child_states: &[LayoutChildMeasurable],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    fill_sorted_placement_indices(placements, placement_indices);
    let mut lines = AlignmentLines::default();
    for (index, child) in child_states.iter().enumerate() {
        let record = child.record();
        if !record.measured_this_pass() {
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
    child_states: &[LayoutChildMeasurable],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) {
    placement_indices.clear();
    let in_child_order = placements.len() == child_states.len()
        && placements
            .iter()
            .zip(child_states)
            .all(|(placement, child)| placement.node_id == child.record().child_id());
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
