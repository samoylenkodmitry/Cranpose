// The placements of a measure and what a parent takes from the children they
// place.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::{AlignmentLines, Placement};

use crate::widgets::nodes::LayoutParts;

// The placements of one measure, read child by child in the order of the
// children.
pub(in crate::layout) struct ChildPlacements<'a> {
    placements: &'a [Placement],
    // The placement of the next child, while they stand in the children's
    // order.
    next: usize,
    // The positions in `placements` by child id, once a child stands out of
    // order. Empty before that.
    sorted: &'a mut Vec<usize>,
}

impl<'a> ChildPlacements<'a> {
    #[inline]
    pub(in crate::layout) fn new(placements: &'a [Placement], sorted: &'a mut Vec<usize>) -> Self {
        sorted.clear();
        Self {
            placements,
            next: 0,
            sorted,
        }
    }

    // The placement of `child`, which stands behind the children asked for
    // before it.
    #[inline]
    pub(super) fn of(&mut self, child: NodeId) -> Option<&'a Placement> {
        if self.sorted.is_empty() {
            let placement = self.placements.get(self.next)?;
            if placement.node_id == child {
                self.next += 1;
                return Some(placement);
            }
        }
        self.of_sorted(child)
    }

    #[cold]
    #[inline(never)]
    fn of_sorted(&mut self, child: NodeId) -> Option<&'a Placement> {
        let placements = self.placements;
        if self.sorted.is_empty() {
            self.sorted.extend(0..placements.len());
            // The sort every caller shares: a sort of its own for these
            // positions costs a 32-bit board 9.6 KB of flash.
            sort_positions(self.sorted, &mut |a, b| {
                (placements[a].node_id, a).cmp(&(placements[b].node_id, b))
            });
        }
        let first = self
            .sorted
            .partition_point(|&index| placements[index].node_id < child);
        placements
            .get(*self.sorted.get(first)?)
            .filter(|placement| placement.node_id == child)
    }
}

// Adds the baselines of `child`, which `placement` places, to those of its
// parent.
#[inline]
pub(super) fn merge_child_lines(
    lines: &mut AlignmentLines,
    child: &LayoutParts,
    placement: &Placement,
) {
    if let Some(child_lines) = child.cache().held_alignment_lines() {
        lines.merge(child_lines.translated(placement.y));
    }
}

// The baselines that a measure takes from the children it placed, for a
// modifier around it that asks for them before the children are placed.
pub(in crate::layout) fn inherited_alignment_lines(
    child_states: &[Rc<LayoutParts>],
    mut placements: ChildPlacements<'_>,
) -> AlignmentLines {
    let mut lines = AlignmentLines::default();
    for child in child_states {
        let record = child.record();
        if record.measured_this_pass()
            && let Some(placement) = placements.of(record.child_id())
        {
            merge_child_lines(&mut lines, child, placement);
        }
    }
    lines
}
