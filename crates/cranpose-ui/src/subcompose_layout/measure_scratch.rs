//! The buffers a subcompose node's measure fills, kept between passes.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_foundation::lazy::LazyItemRoots;
use cranpose_ui_layout::{MeasureResult, Placement};

use crate::{layout::MeasuredNode, modifier::Size};

const INDEX_MAP_THRESHOLD: usize = 16;

struct MeasuredEntry {
    node_id: NodeId,
    node_generation: u32,
    measured: MeasuredNode,
    placed: bool,
}

// The children a pass that composes measured, stored in insertion order in one
// reused vector. Sequential placement reads `entries[next_place]` directly;
// duplicate measures or out-of-order placements fall back to an inline scan or
// a lazily populated index map, avoiding per-child TLS side tables.
#[derive(Default)]
pub(crate) struct MeasuredSlots {
    entries: Vec<MeasuredEntry>,
    placed_count: usize,
    next_place: usize,
    last_index: Option<usize>,
    seen_bits: u64,
    by_node: Option<HashMap<NodeId, usize>>,
}

impl MeasuredSlots {
    #[inline]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.placed_count = 0;
        self.next_place = 0;
        self.last_index = None;
        self.seen_bits = 0;
        if let Some(map) = &mut self.by_node {
            map.clear();
        }
    }

    pub(crate) fn clear_last_measured(&mut self) {
        self.last_index = None;
    }

    #[inline]
    fn push_entry(&mut self, (child_id, node_generation): (NodeId, u32), measured: &MeasuredNode) {
        let index = self.entries.len();
        self.entries.push(MeasuredEntry {
            node_id: child_id,
            node_generation,
            measured: *measured,
            placed: false,
        });
        if let Some(map) = &mut self.by_node {
            map.insert(child_id, index);
        }
        self.last_index = Some(index);
    }

    #[inline]
    pub(crate) fn record(
        &mut self,
        (child_id, node_generation): (NodeId, u32),
        measured: &MeasuredNode,
    ) {
        let bit = 1u64 << (child_id.0 & 63);
        if self.seen_bits & bit == 0 {
            self.seen_bits |= bit;
            self.push_entry((child_id, node_generation), measured);
            return;
        }
        self.record_collision((child_id, node_generation), measured);
    }

    #[cold]
    #[inline(never)]
    fn record_collision(
        &mut self,
        (child_id, node_generation): (NodeId, u32),
        measured: &MeasuredNode,
    ) {
        if let Some(index) = self.find_index(child_id, node_generation) {
            self.entries[index].measured = *measured;
            self.last_index = Some(index);
            return;
        }
        self.push_entry((child_id, node_generation), measured);
    }

    pub(crate) fn last_measured(&self, child_id: NodeId) -> Option<MeasuredNode> {
        let entry = self.entries.get(self.last_index?)?;
        (entry.node_id == child_id).then_some(entry.measured)
    }

    pub(crate) fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(crate) fn has_unplaced(&self) -> bool {
        self.placed_count < self.entries.len()
    }

    pub(crate) fn mark_placed(&mut self, child: (NodeId, u32)) {
        let _: Option<&MeasuredNode> = self.take_placed(child);
    }

    #[inline]
    pub(crate) fn take_placed(
        &mut self,
        (child_id, node_generation): (NodeId, u32),
    ) -> Option<&MeasuredNode> {
        let index = self.next_place;
        if self.entries.get(index).is_some_and(|entry| {
            entry.node_id == child_id && entry.node_generation == node_generation
        }) {
            self.next_place = index + 1;
            let entry = &mut self.entries[index];
            if !entry.placed {
                entry.placed = true;
                self.placed_count += 1;
            }
            return Some(&entry.measured);
        }
        self.take_placed_out_of_order(child_id, node_generation)
    }

    #[cold]
    #[inline(never)]
    fn take_placed_out_of_order(
        &mut self,
        child_id: NodeId,
        node_generation: u32,
    ) -> Option<&MeasuredNode> {
        let index = self.find_index(child_id, node_generation)?;
        self.next_place = index + 1;
        let entry = self.entries.get_mut(index)?;
        if !entry.placed {
            entry.placed = true;
            self.placed_count += 1;
        }
        Some(&entry.measured)
    }

    fn find_index(&mut self, child_id: NodeId, node_generation: u32) -> Option<usize> {
        if self.by_node.is_none() && self.entries.len() >= INDEX_MAP_THRESHOLD {
            let mut map = HashMap::default();
            map.reserve(self.entries.len());
            for (index, entry) in self.entries.iter().enumerate() {
                map.insert(entry.node_id, index);
            }
            self.by_node = Some(map);
        }
        if let Some(map) = &self.by_node {
            if let Some(&index) = map.get(&child_id)
                && let Some(entry) = self.entries.get(index)
                && entry.node_id == child_id
                && entry.node_generation == node_generation
            {
                return Some(index);
            }
            return self.entries.iter().rposition(|entry| {
                entry.node_id == child_id && entry.node_generation == node_generation
            });
        }
        self.entries.iter().rposition(|entry| {
            entry.node_id == child_id && entry.node_generation == node_generation
        })
    }

    // Retains only children measured in this pass that were not placed.
    #[inline]
    pub(crate) fn finish(&mut self) {
        self.last_index = None;
        self.next_place = 0;
        self.seen_bits = 0;
        if let Some(map) = &mut self.by_node {
            map.clear();
        }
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
