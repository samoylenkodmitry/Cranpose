//! The dirty nodes of a scene update: the update that each still waits for
//! and the order in which they take them.

use cranpose_core::{
    NodeId, RecordId,
    collections::{
        growth_slack::GrowthSlack as _,
        ordered_nodes::{NodePlace, OrderedNodes},
    },
};

use crate::{
    NodeUpdate,
    scene_store::{DrawnAs, SceneStore},
};

// The nodes that an update names, in the order in which it names them.
#[derive(Default)]
pub(crate) struct DirtyNodes {
    nodes: OrderedNodes<Dirt>,
    // The first node of each chain still to visit, the chain to go first
    // last.
    chains: Vec<Option<NodePlace>>,
    // The node to visit next, before the chains.
    next: Option<NodePlace>,
    // Reused scratch for grouping leaves by parent when layout and draw lanes
    // name sibling leaves in separate waves.
    leaves: Vec<LeafOrder>,
}

#[derive(Clone, Copy)]
struct LeafOrder {
    parent: usize,
    node: NodeId,
    place: NodePlace,
}

struct Dirt {
    // `None` once the node took its update.
    update: Option<NodeUpdate>,
    // The node after this one in its chain.
    next: Option<NodePlace>,
}

impl Dirt {
    fn of(update: NodeUpdate) -> Self {
        Self {
            update: Some(update),
            next: None,
        }
    }
}

// The chain of the nodes that hold no records beneath them.
const LEAVES: usize = 0;

impl DirtyNodes {
    // Forgets every node, with room for `named` others.
    pub(super) fn clear(&mut self, named: usize) {
        self.nodes.clear_for(named);
    }

    // Gives back the room a burst of dirty nodes took.
    pub(super) fn trim(&mut self) {
        self.clear(0);
        self.chains.clear();
        self.leaves.clear();
        self.nodes.trim_growth_slack();
        self.chains.trim_growth_slack();
        self.leaves.trim_growth_slack();
    }

    // The update that `node` waits for, `None` when no update named it.
    #[inline]
    pub(super) fn update_of(&mut self, node: NodeId) -> Option<&mut Option<NodeUpdate>> {
        Some(&mut self.nodes.value(node)?.update)
    }

    // Names `node` with `update`. A node named before keeps the update that
    // it returns.
    #[inline]
    pub(super) fn name(
        &mut self,
        node: NodeId,
        update: NodeUpdate,
    ) -> Option<&mut Option<NodeUpdate>> {
        let dirt = self.nodes.add(node, Dirt::of(update))?;
        Some(&mut dirt.update)
    }

    // Lets `node` wait for `update`, whatever it waited for before.
    #[inline(never)]
    pub(super) fn insert(&mut self, node: NodeId, update: NodeUpdate) {
        if let Some(held) = self.name(node, update) {
            *held = Some(update);
        }
    }

    pub(super) fn take(&mut self, node: NodeId) -> Option<NodeUpdate> {
        self.update_of(node)?.take()
    }

    // The places of the nodes named so far.
    pub(super) fn places(&self) -> impl Iterator<Item = NodePlace> + use<> {
        self.nodes.places()
    }

    // The node at `place` while it waits for its update.
    pub(super) fn waiting_at(&self, place: NodePlace) -> Option<NodeId> {
        let (node, dirt) = self.nodes.at(place);
        dirt.update.map(|_| node)
    }

    pub(super) fn all_taken(&self) -> bool {
        self.nodes.values().all(|dirt| dirt.update.is_none())
    }

    // Puts the nodes that wait in the order in which `take_next` gives them.
    // The update of a record may rewrite or drop the records beneath it, so
    // the nodes whose records lie nearest the root go first and those that
    // hold no records beneath them go last. Leaves stay in their arrival order
    // when their parents already appear monotonically; when separate layout
    // and draw lanes split siblings across waves, leaves group by parent so
    // siblings share parent lineage and emit adjacent window damage. Of
    // several nodes, those the store does not draw stay out.
    pub(super) fn sort(&mut self, store: &SceneStore) {
        self.chains.clear();
        self.next = None;
        if self.nodes.len() == 1 {
            self.chains.extend(self.nodes.places().map(Some));
            return;
        }
        self.chains.push(None);
        let mut depths = Depths::default();
        let mut last_leaf_parent = usize::MAX;
        let mut leaves_unordered = false;
        for place in self.nodes.places().rev() {
            let (node, dirt) = self.nodes.at_mut(place);
            if dirt.update.is_none() {
                continue;
            }
            let chain = match store.drawn_as(node) {
                Some(DrawnAs::Leaf { parent }) => {
                    let parent_index = parent.index();
                    if parent_index > last_leaf_parent {
                        leaves_unordered = true;
                    }
                    last_leaf_parent = parent_index;
                    LEAVES
                }
                Some(DrawnAs::Container { parent }) => LEAVES + 1 + depths.of(store, parent),
                None => continue,
            };
            if self.chains.len() <= chain {
                self.chains.resize(chain + 1, None);
            }
            dirt.next = self.chains[chain].replace(place);
        }
        if leaves_unordered {
            self.order_leaves(store);
        }
        self.chains[LEAVES + 1..].reverse();
    }

    #[inline(never)]
    fn order_leaves(&mut self, store: &SceneStore) {
        self.leaves.clear();
        let mut cursor = self.chains[LEAVES];
        while let Some(place) = cursor {
            let (node, dirt) = self.nodes.at(place);
            cursor = dirt.next;
            if let Some(DrawnAs::Leaf { parent }) = store.drawn_as(node) {
                self.leaves.push(LeafOrder {
                    parent: parent.index(),
                    node,
                    place,
                });
            }
        }
        self.leaves
            .sort_unstable_by_key(|leaf| (leaf.parent, leaf.node));
        let mut head = None;
        for leaf in self.leaves.iter().rev() {
            self.nodes.at_mut(leaf.place).1.next = head;
            head = Some(leaf.place);
        }
        self.chains[LEAVES] = head;
        self.leaves.clear();
    }

    // The next node in the order that still waits, with its update, which
    // this takes.
    pub(super) fn take_next(&mut self) -> Option<(NodeId, NodeUpdate)> {
        loop {
            let Some(place) = self.next else {
                self.next = self.chains.pop()?;
                continue;
            };
            let (node, dirt) = self.nodes.at_mut(place);
            self.next = dirt.next;
            if let Some(update) = dirt.update.take() {
                return Some((node, update));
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
