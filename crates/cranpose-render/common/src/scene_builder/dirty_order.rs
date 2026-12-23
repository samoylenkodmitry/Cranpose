//! The order in which the dirty nodes of a scene update take their updates.

use cranpose_core::{NodeId, RecordId, collections::growth_slack::GrowthSlack as _};

use crate::scene_store::SceneStore;

// The dirty nodes of an update. The update of a record may rewrite or drop
// the records beneath it, so the nodes whose records lie nearest the root go
// first. Siblings come together, and share what the records above them pass
// down.
#[derive(Default)]
pub(crate) struct DirtyOrder(Vec<Place>);

// A dirty node, the row of the record that holds its outermost record, and
// how many records hold that one.
#[derive(Clone, Copy)]
struct Place {
    node: NodeId,
    parent: u32,
    depth: u32,
}

impl Place {
    fn unknown(node: NodeId) -> Self {
        Self {
            node,
            parent: 0,
            depth: 0,
        }
    }

    // The order of the places by depth, parent and node, as one number: a
    // sort compares it without a branch for each part.
    fn key(&self) -> u128 {
        let parent = u64::from(self.depth) << 32 | u64::from(self.parent);
        u128::from(parent) << 64 | self.node.0 as u128
    }
}

impl DirtyOrder {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn push(&mut self, node: NodeId) {
        self.0.push(Place::unknown(node));
    }

    pub(super) fn refill(&mut self, nodes: impl Iterator<Item = NodeId>) {
        self.clear();
        self.0.extend(nodes.map(Place::unknown));
    }

    // Gives back the room a burst of dirty nodes took.
    pub(super) fn trim(&mut self) {
        self.0.trim_growth_slack();
    }

    // Puts the nodes nearest the root first. Of several, those that
    // `parent_of` finds no record above for leave.
    pub(super) fn sort(
        &mut self,
        store: &SceneStore,
        parent_of: impl Fn(NodeId) -> Option<RecordId>,
    ) {
        if self.0.len() < 2 {
            return;
        }
        let mut depths = Depths::default();
        self.0.retain_mut(|place| {
            let Some(parent) = parent_of(place.node) else {
                return false;
            };
            place.parent = parent.index() as u32;
            place.depth = depths.of(store, parent);
            true
        });
        self.0.sort_unstable_by_key(Place::key);
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = NodeId> {
        self.0.iter().map(|place| place.node)
    }
}

const KNOWN_DEPTHS: usize = 32;

// The depths of the records last asked for, each at the place its row picks:
// a walk to the root ends at the first of them.
#[derive(Default)]
struct Depths([Option<(RecordId, u32)>; KNOWN_DEPTHS]);

impl Depths {
    // How many records hold `record`.
    fn of(&mut self, store: &SceneStore, record: RecordId) -> u32 {
        let mut current = record;
        let mut steps = 0;
        let depth = loop {
            if let Some((known, depth)) = self.0[current.index() % KNOWN_DEPTHS]
                && known == current
            {
                break depth + steps;
            }
            let Some(parent) = store.parent(current) else {
                break steps;
            };
            current = parent;
            steps += 1;
        };
        self.0[record.index() % KNOWN_DEPTHS] = Some((record, depth));
        depth
    }
}
