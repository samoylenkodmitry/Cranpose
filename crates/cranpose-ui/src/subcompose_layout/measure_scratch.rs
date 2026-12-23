//! The buffers a subcompose node's measure fills, kept between passes.

use std::{cell::RefCell, num::NonZeroU32, rc::Rc};

use cranpose_core::NodeId;
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{MeasureResult, Placement};

use crate::{layout::MeasuredNode, modifier::Size};

// One-based slot inside a subcompose parent's measured-child scratch vector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SubcomposeSlot(NonZeroU32);

impl SubcomposeSlot {
    fn from_index(index: usize) -> Option<Self> {
        let one_based = u32::try_from(index.checked_add(1)?).ok()?;
        NonZeroU32::new(one_based).map(Self)
    }

    fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

struct MeasuredEntry {
    node_id: NodeId,
    node_generation: u32,
    measured: MeasuredNode,
    placed: bool,
}

// The children a pass that composes measured, stored in insertion order in one
// reused vector and indexed by each child's stable slot during placement.
#[derive(Default)]
pub(crate) struct MeasuredSlots {
    entries: Vec<MeasuredEntry>,
    placed_count: usize,
    last_slot: Option<SubcomposeSlot>,
}

impl MeasuredSlots {
    #[inline]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.placed_count = 0;
        self.last_slot = None;
    }

    pub(crate) fn clear_last_measured(&mut self) {
        self.last_slot = None;
    }

    #[inline]
    pub(crate) fn record(
        &mut self,
        slot: Option<SubcomposeSlot>,
        (child_id, node_generation): (NodeId, u32),
        measured: &MeasuredNode,
    ) -> Option<SubcomposeSlot> {
        let assigned = if self.entries.is_empty() {
            Some(SubcomposeSlot(NonZeroU32::MIN))
        } else {
            if let Some(slot) = slot
                && let Some(entry) = self.entries.get_mut(slot.index())
                && entry.node_id == child_id
                && entry.node_generation == node_generation
            {
                entry.measured = *measured;
                self.last_slot = Some(slot);
                return Some(slot);
            }
            SubcomposeSlot::from_index(self.entries.len())
        };
        self.entries.push(MeasuredEntry {
            node_id: child_id,
            node_generation,
            measured: *measured,
            placed: false,
        });
        self.last_slot = assigned;
        assigned
    }

    pub(crate) fn last_measured(&self, child_id: NodeId) -> Option<MeasuredNode> {
        let slot = self.last_slot?;
        let entry = self.entries.get(slot.index())?;
        (entry.node_id == child_id).then_some(entry.measured)
    }

    pub(crate) fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(crate) fn has_unplaced(&self) -> bool {
        self.placed_count < self.entries.len()
    }

    pub(crate) fn mark_placed(
        &mut self,
        slot: SubcomposeSlot,
        (child_id, node_generation): (NodeId, u32),
    ) {
        if let Some(entry) = self.entries.get_mut(slot.index())
            && entry.node_id == child_id
            && entry.node_generation == node_generation
            && !entry.placed
        {
            entry.placed = true;
            self.placed_count += 1;
        }
    }

    #[inline]
    pub(crate) fn take_placed(
        &mut self,
        slot: Option<SubcomposeSlot>,
        (child_id, node_generation): (NodeId, u32),
    ) -> Option<&MeasuredNode> {
        let index = match slot {
            Some(slot)
                if self.entries.get(slot.index()).is_some_and(|entry| {
                    entry.node_id == child_id && entry.node_generation == node_generation
                }) =>
            {
                slot.index()
            }
            _ => self.find_index(child_id, node_generation)?,
        };
        let entry = self.entries.get_mut(index)?;
        if !entry.placed {
            entry.placed = true;
            self.placed_count += 1;
        }
        Some(&entry.measured)
    }

    #[cold]
    #[inline(never)]
    fn find_index(&self, child_id: NodeId, node_generation: u32) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.node_id == child_id && entry.node_generation == node_generation)
    }

    // Retains only children measured in this pass that were not placed.
    #[inline]
    pub(crate) fn finish(&mut self) {
        self.last_slot = None;
        if self.placed_count == self.entries.len() {
            self.entries.clear();
            self.placed_count = 0;
            return;
        }
        self.entries.retain(|entry| !entry.placed);
        self.placed_count = 0;
    }

    pub(crate) fn unplaced_children(&self) -> impl Iterator<Item = (NodeId, u32)> + '_ {
        self.entries
            .iter()
            .map(|entry| (entry.node_id, entry.node_generation))
    }
}

pub(crate) type MeasuredChildren = RefCell<MeasuredSlots>;

// The buffers a measure pass of a subcompose node fills, kept on the node
// between passes.
#[derive(Default)]
pub(crate) struct MeasureScratch {
    pub(super) placements: Vec<Placement>,
    // The roots the policy placed, each with its measurement, in the order
    // of the placements, where it placed lazy items: empty otherwise.
    pub(super) placed_roots: Vec<Rc<LazyItemRoots>>,
}

impl MeasureScratch {
    pub(super) fn layout_with_placed_roots(
        &mut self,
        width: f32,
        height: f32,
        build: impl FnOnce(&mut Vec<Placement>, &mut Vec<Rc<LazyItemRoots>>),
    ) -> MeasureResult {
        self.placements.clear();
        self.placed_roots.clear();
        build(&mut self.placements, &mut self.placed_roots);
        MeasureResult::new(Size { width, height }, std::mem::take(&mut self.placements))
    }

    pub(super) fn recycle_placements(&mut self, mut placements: Vec<Placement>) {
        placements.clear();
        if placements.capacity() > self.placements.capacity() {
            self.placements = placements;
        }
    }

    pub(super) fn recycle_placed_roots(&mut self, mut placed_roots: Vec<Rc<LazyItemRoots>>) {
        placed_roots.clear();
        if placed_roots.capacity() > self.placed_roots.capacity() {
            self.placed_roots = placed_roots;
        }
    }
}
