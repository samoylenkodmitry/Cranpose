use std::cell::RefCell;

use cranpose_core::NodeId;
use cranpose_ui_layout::Placement;

use super::alignment_line_reads::OpenChains;

#[derive(Default)]
pub(crate) struct FrameLayoutArena {
    // The placement lists of the measures that ran, for the next ones to take.
    lists: Vec<Vec<Placement>>,
    // Lazy scratch index lists used only when children are placed out of order.
    sorted_indices: Vec<Vec<usize>>,
    // The nodes the dirty bubbles started from, which a pass takes.
    pub(super) dirty_roots: Vec<NodeId>,
    /// The marks a pass that starts from the dirty nodes cleared.
    pub(super) cleared_marks: Vec<(NodeId, crate::widgets::nodes::LayoutDirt)>,
    pub(super) open_chains: OpenChains,
}

impl FrameLayoutArena {
    pub(super) fn take_sorted_indices(&mut self) -> Vec<usize> {
        self.sorted_indices.pop().unwrap_or_default()
    }

    pub(super) fn return_sorted_indices(&mut self, mut indices: Vec<usize>) {
        indices.clear();
        self.sorted_indices.push(indices);
    }
}

#[cfg(test)]
impl FrameLayoutArena {
    pub(crate) fn available_placement_scratch_count(&self) -> usize {
        self.lists.len()
    }

    pub(crate) fn seed_placement_scratch_for_test(&mut self) {
        self.lists.push(Vec::with_capacity(1));
    }
}

pub(super) struct VecPools<'a> {
    arena: &'a RefCell<FrameLayoutArena>,
    pub(super) placements: Vec<Placement>,
}

impl<'a> VecPools<'a> {
    pub(super) fn acquire(arena: &'a RefCell<FrameLayoutArena>) -> Self {
        let placements = arena.borrow_mut().lists.pop().unwrap_or_default();
        Self { arena, placements }
    }
}

impl Drop for VecPools<'_> {
    fn drop(&mut self) {
        let mut placements = std::mem::take(&mut self.placements);
        placements.clear();
        self.arena.borrow_mut().lists.push(placements);
    }
}
