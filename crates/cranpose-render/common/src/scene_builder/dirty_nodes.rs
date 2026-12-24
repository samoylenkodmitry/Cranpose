//! The dirty nodes of a scene update: the update that each still waits for
//! and the order in which they take them.

use std::num::NonZeroU32;

use cranpose_core::{NodeId, RecordId, collections::growth_slack::GrowthSlack as _};

use crate::{
    NodeUpdate,
    scene_store::{DrawnAs, SceneStore},
};

// The nodes that an update names. Their room follows how many it names, not
// how many the tree holds: a node without an update costs nothing.
#[derive(Default)]
pub(crate) struct DirtyNodes {
    // The nodes in the order they came in.
    places: Vec<Place>,
    // Where the place of a node lies: at the slot its id picks, or at the
    // first free one behind.
    table: Vec<Option<Link>>,
    // How far the product of an id and `SPREAD` moves down to a slot.
    shift: u32,
    // The nodes still to visit, those to go first in the last chain.
    chains: Vec<Option<Link>>,
    // The node to visit next, before the chains.
    next: Option<Link>,
}

#[derive(Clone, Copy)]
struct Place {
    node: NodeId,
    // The node after this one in its chain.
    next: Option<Link>,
    // `None` once the node took its update.
    update: Option<NodeUpdate>,
}

// An index into the places, kept one higher: no link takes no room.
#[derive(Clone, Copy)]
struct Link(NonZeroU32);

impl Link {
    #[inline]
    fn to(index: usize) -> Self {
        u32::try_from(index)
            .ok()
            .and_then(|index| NonZeroU32::MIN.checked_add(index))
            .map(Self)
            .expect("an update names fewer than 2^32 nodes")
    }

    #[inline]
    fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

// 2^32 over the golden ratio: ids a fixed step apart, as those of the rows of
// a list, spread over the whole table.
const SPREAD: usize = 0x9e37_79b9;
const MIN_SLOTS: usize = 4;

// The chain of the nodes that hold no records beneath them.
const LEAVES: usize = 0;

impl DirtyNodes {
    // Forgets every node, with room for `named` others.
    pub(super) fn clear(&mut self, named: usize) {
        self.places.clear();
        self.lay_table((named + named / 2).next_power_of_two());
    }

    // Gives back the room a burst of dirty nodes took.
    pub(super) fn trim(&mut self) {
        self.clear(0);
        self.chains.clear();
        self.places.trim_growth_slack();
        self.table.trim_growth_slack();
        self.chains.trim_growth_slack();
    }

    fn lay_table(&mut self, slots: usize) {
        let slots = slots.max(MIN_SLOTS);
        self.shift = u32::BITS - slots.trailing_zeros();
        self.table.clear();
        self.table.resize(slots, None);
    }

    // The place of `node`, or the slot that takes its link.
    #[inline]
    fn find(&self, node: NodeId) -> Result<Link, usize> {
        let last = self.table.len() - 1;
        let mut slot = (node.0.wrapping_mul(SPREAD) >> self.shift) & last;
        while let Some(link) = self.table[slot] {
            if self.places[link.index()].node == node {
                return Ok(link);
            }
            slot = (slot + 1) & last;
        }
        Err(slot)
    }

    // The update that `node` waits for, `None` when it waits for none.
    #[inline]
    pub(super) fn update_of(&mut self, node: NodeId) -> Option<&mut Option<NodeUpdate>> {
        let link = self.find(node).ok()?;
        Some(&mut self.places[link.index()].update)
    }

    // The update that `node` waits for, to set: names the node if none did.
    #[inline]
    pub(super) fn entry(&mut self, node: NodeId) -> &mut Option<NodeUpdate> {
        let index = match self.find(node) {
            Ok(link) => link.index(),
            Err(slot) => {
                let index = self.places.len();
                self.table[slot] = Some(Link::to(index));
                self.places.push(Place {
                    node,
                    next: None,
                    update: None,
                });
                if self.places.len() * 4 > self.table.len() * 3 {
                    self.grow_table();
                }
                index
            }
        };
        &mut self.places[index].update
    }

    #[cold]
    #[inline(never)]
    fn grow_table(&mut self) {
        self.lay_table(self.table.len() * 2);
        for index in 0..self.places.len() {
            if let Err(slot) = self.find(self.places[index].node) {
                self.table[slot] = Some(Link::to(index));
            }
        }
    }

    pub(super) fn insert(&mut self, node: NodeId, update: NodeUpdate) {
        *self.entry(node) = Some(update);
    }

    pub(super) fn take(&mut self, node: NodeId) -> Option<NodeUpdate> {
        self.update_of(node)?.take()
    }

    // How many nodes were named, those that took their update included.
    pub(super) fn named(&self) -> usize {
        self.places.len()
    }

    // The node named at `index` while it waits for its update.
    pub(super) fn waiting_at(&self, index: usize) -> Option<NodeId> {
        let place = self.places[index];
        place.update.map(|_| place.node)
    }

    pub(super) fn all_taken(&self) -> bool {
        self.places.iter().all(|place| place.update.is_none())
    }

    // Puts the nodes that wait in the order in which `take_next` gives them.
    // The update of a record may rewrite or drop the records beneath it, so
    // the nodes whose records lie nearest the root go first and those that
    // hold no records beneath them go last. The nodes of a chain keep the
    // order they came in: a layout pass and the sets of nodes to draw again
    // name siblings together, which share what the records above them pass
    // down. Of several nodes, those the store does not draw stay out.
    pub(super) fn sort(&mut self, store: &SceneStore) {
        self.chains.clear();
        self.next = None;
        if let [place] = &mut self.places[..] {
            place.next = None;
            self.next = Some(Link::to(0));
            return;
        }
        self.chains.push(None);
        let mut depths = Depths::default();
        for (index, place) in self.places.iter_mut().enumerate().rev() {
            if place.update.is_none() {
                continue;
            }
            let chain = match store.drawn_as(place.node) {
                Some(DrawnAs::Leaf) => LEAVES,
                Some(DrawnAs::Container { parent }) => LEAVES + 1 + depths.of(store, parent),
                None => continue,
            };
            if self.chains.len() <= chain {
                self.chains.resize(chain + 1, None);
            }
            place.next = self.chains[chain].replace(Link::to(index));
        }
        self.chains[LEAVES + 1..].reverse();
    }

    // The next node in the order that still waits, with its update, which
    // this takes.
    pub(super) fn take_next(&mut self) -> Option<(NodeId, NodeUpdate)> {
        loop {
            let Some(link) = self.next else {
                self.next = self.chains.pop()?;
                continue;
            };
            let place = &mut self.places[link.index()];
            self.next = place.next;
            if let Some(update) = place.update.take() {
                return Some((place.node, update));
            }
        }
    }
}

const KNOWN_DEPTHS: usize = 32;

// The depths of the records last asked for, each at the place its row picks:
// a walk to the root ends at the first of them.
#[derive(Default)]
struct Depths([Option<(RecordId, u32)>; KNOWN_DEPTHS]);

impl Depths {
    #[inline]
    fn known(&self, record: RecordId) -> Option<u32> {
        self.0[record.index() % KNOWN_DEPTHS]
            .filter(|&(known, _)| known == record)
            .map(|(_, depth)| depth)
    }

    // How many records hold `record`.
    #[inline]
    fn of(&mut self, store: &SceneStore, record: RecordId) -> usize {
        self.known(record)
            .unwrap_or_else(|| self.climb(store, record)) as usize
    }

    #[inline(never)]
    fn climb(&mut self, store: &SceneStore, record: RecordId) -> u32 {
        let mut current = record;
        let mut steps = 0;
        let depth = loop {
            let Some(parent) = store.parent(current) else {
                break steps;
            };
            current = parent;
            steps += 1;
            if let Some(depth) = self.known(current) {
                break depth + steps;
            }
        };
        self.0[record.index() % KNOWN_DEPTHS] = Some((record, depth));
        depth
    }
}
