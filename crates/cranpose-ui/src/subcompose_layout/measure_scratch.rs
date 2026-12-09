//! The buffers a subcompose node's measure fills, kept between passes.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{MeasureResult, Placement};

use crate::{layout::MeasuredNode, modifier::Size};

// Whether placed children were already removed from the map during placement.
#[derive(Clone, Copy)]
pub(crate) enum PlacementRemoval {
    RemovedDuringPlacement,
    FilterPlacements,
}

// The children a pass that composes measured, keeping insertion order so
// unplaced measured children are recorded deterministically after placement.
#[derive(Default)]
pub(crate) struct MeasuredChildrenMap {
    measured: HashMap<NodeId, MeasuredNode>,
    order: Vec<NodeId>,
}

impl MeasuredChildrenMap {
    pub(crate) fn clear(&mut self) {
        self.measured.clear();
        self.order.clear();
    }

    pub(crate) fn insert(&mut self, child_id: NodeId, measured: MeasuredNode) {
        if self.measured.insert(child_id, measured).is_none() {
            self.order.push(child_id);
        }
    }

    pub(crate) fn get(&self, child_id: NodeId) -> Option<MeasuredNode> {
        self.measured.get(&child_id).copied()
    }

    pub(crate) fn remove(&mut self, child_id: NodeId) -> Option<MeasuredNode> {
        self.measured.remove(&child_id)
    }

    // Retains only children measured in this pass that were not placed.
    pub(crate) fn finish(&mut self, placements: &[Placement], removal: PlacementRemoval) {
        if self.measured.is_empty() {
            self.order.clear();
            return;
        }
        if matches!(removal, PlacementRemoval::FilterPlacements) {
            if self.order.len() <= 4 {
                self.order
                    .retain(|id| !placements.iter().any(|placement| placement.node_id == *id));
                self.measured.clear();
                return;
            }
            for placement in placements {
                self.measured.remove(&placement.node_id);
            }
        }
        let measured = &self.measured;
        self.order.retain(|id| measured.contains_key(id));
        self.measured.clear();
    }

    pub(crate) fn unplaced(&self) -> &[NodeId] {
        &self.order
    }

    #[cfg(test)]
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.measured.reserve(additional);
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.measured.capacity()
    }
}

pub(crate) type MeasuredChildren = RefCell<MeasuredChildrenMap>;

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
