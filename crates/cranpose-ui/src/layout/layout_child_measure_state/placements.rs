// The placements of a measure, for the children that they place.

use std::cell::RefCell;

use cranpose_core::NodeId;
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::Placement;

use super::super::frame_layout_arena::FrameLayoutArena;

// The placements of one measure, read child by child in the order of the
// children.
pub(in crate::layout) struct ChildPlacements<'a> {
    placements: &'a [Placement],
    // The placement of the next child, while they stand in the children's
    // order.
    next: usize,
    // The positions in `placements` by child id, acquired lazily from `arena`
    // only once a child stands out of order.
    sorted: Option<Vec<usize>>,
    arena: Option<&'a RefCell<FrameLayoutArena>>,
}

impl<'a> ChildPlacements<'a> {
    #[inline]
    pub(in crate::layout) fn new(
        placements: &'a [Placement],
        arena: Option<&'a RefCell<FrameLayoutArena>>,
    ) -> Self {
        Self {
            placements,
            next: 0,
            sorted: None,
            arena,
        }
    }

    // The placement of `child`, which stands behind the children asked for
    // before it.
    #[inline]
    pub(in crate::layout) fn of(&mut self, child: NodeId) -> Option<&'a Placement> {
        if self.sorted.is_none() {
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
        let sorted = self.sorted.get_or_insert_with(|| {
            let mut indices = self
                .arena
                .and_then(|arena| arena.try_borrow_mut().ok())
                .map_or_else(Vec::new, |mut arena| arena.take_sorted_indices());
            indices.clear();
            indices.extend(0..placements.len());
            // The sort every caller shares: a sort of its own for these
            // positions costs a 32-bit board 9.6 KB of flash.
            sort_positions(&mut indices, &mut |a, b| {
                (placements[a].node_id, a).cmp(&(placements[b].node_id, b))
            });
            indices
        });
        let first = sorted.partition_point(|&index| placements[index].node_id < child);
        placements
            .get(*sorted.get(first)?)
            .filter(|placement| placement.node_id == child)
    }
}

impl Drop for ChildPlacements<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Some(sorted) = self.sorted.take() {
            return_sorted(self.arena, sorted);
        }
    }
}

#[cold]
#[inline(never)]
fn return_sorted(arena: Option<&RefCell<FrameLayoutArena>>, sorted: Vec<usize>) {
    if let Some(arena) = arena
        && let Ok(mut arena) = arena.try_borrow_mut()
    {
        arena.return_sorted_indices(sorted);
    }
}
