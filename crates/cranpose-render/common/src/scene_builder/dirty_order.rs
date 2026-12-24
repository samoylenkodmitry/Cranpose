//! The order in which the dirty nodes of a scene update take their updates.

use std::{iter::successors, num::NonZeroUsize};

use cranpose_core::{NodeId, RecordId, collections::growth_slack::GrowthSlack as _};

use crate::scene_store::SceneStore;

// The dirty nodes of an update. The update of a record may rewrite or drop
// the records beneath it, so the nodes whose records lie nearest the root go
// first. Those at one depth keep the order they came in, in which a layout
// pass names siblings together: they share what the records above them pass
// down.
#[derive(Default)]
pub(crate) struct DirtyOrder {
    places: Vec<Place>,
    // The nodes at each depth, the nearest to the root first.
    chains: Vec<Option<Chain>>,
}

// A dirty node and the place of the next one at its depth: a later place,
// so never the first.
#[derive(Clone, Copy)]
struct Place {
    node: NodeId,
    next: Option<NonZeroUsize>,
}

impl Place {
    fn alone(node: NodeId) -> Self {
        Self { node, next: None }
    }
}

// The places of the first and the last node at one depth.
#[derive(Clone, Copy)]
struct Chain {
    first: usize,
    last: usize,
}

impl Chain {
    fn of_one(place: usize) -> Self {
        Self {
            first: place,
            last: place,
        }
    }
}

impl DirtyOrder {
    pub(super) fn clear(&mut self) {
        self.places.clear();
        self.chains.clear();
    }

    pub(super) fn push(&mut self, node: NodeId) {
        self.places.push(Place::alone(node));
    }

    pub(super) fn refill(&mut self, nodes: impl Iterator<Item = NodeId>) {
        self.clear();
        self.places.extend(nodes.map(Place::alone));
    }

    // Gives back the room a burst of dirty nodes took.
    pub(super) fn trim(&mut self) {
        self.places.trim_growth_slack();
        self.chains.trim_growth_slack();
    }

    // Puts the nodes nearest the root first. Of several, those that
    // `parent_of` finds no record above for leave.
    pub(super) fn sort(
        &mut self,
        store: &SceneStore,
        parent_of: impl Fn(NodeId) -> Option<RecordId>,
    ) {
        let Self { places, chains } = self;
        chains.clear();
        if places.len() == 1 {
            chains.push(Some(Chain::of_one(0)));
            return;
        }
        let mut depths = Depths::default();
        for place in 0..places.len() {
            let Some(parent) = parent_of(places[place].node) else {
                continue;
            };
            let depth = depths.of(store, parent);
            if chains.len() <= depth {
                chains.resize(depth + 1, None);
            }
            if let Some(chain) = &mut chains[depth] {
                places[chain.last].next = NonZeroUsize::new(place);
                chain.last = place;
            } else {
                chains[depth] = Some(Chain::of_one(place));
            }
        }
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = NodeId> {
        let along = |chain: &Chain| {
            successors(Some(self.places[chain.first]), |place| {
                place.next.map(|next| self.places[next.get()])
            })
        };
        self.chains
            .iter()
            .flatten()
            .flat_map(along)
            .map(|place| place.node)
    }
}

const KNOWN_DEPTHS: usize = 32;

// The depths of the records last asked for, each at the place its row picks:
// a walk to the root ends at the first of them.
#[derive(Default)]
struct Depths([Option<(RecordId, usize)>; KNOWN_DEPTHS]);

impl Depths {
    // How many records hold `record`.
    fn of(&mut self, store: &SceneStore, record: RecordId) -> usize {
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
