//! The order in which the dirty nodes of a scene update take their updates.

use std::{iter::successors, num::NonZeroUsize};

use cranpose_core::{NodeId, RecordId, collections::growth_slack::GrowthSlack as _};

use crate::scene_store::SceneStore;

// The dirty nodes of an update. The update of a record may rewrite or drop
// the records beneath it, so the nodes whose records lie nearest the root go
// first. Those at one depth keep the order they came in: a layout pass and
// the sets of nodes to draw again name siblings together, which share what
// the records above them pass down.
#[derive(Default)]
pub(crate) struct DirtyOrder {
    places: Vec<Place>,
    // The node that goes first.
    first: Option<Link>,
    // The nodes at each depth, the nearest to the root first.
    chains: Vec<Option<Chain>>,
}

// A dirty node and the one that goes after it.
#[derive(Clone, Copy)]
struct Place {
    node: NodeId,
    next: Option<Link>,
}

// An index into the places, kept one higher: no link takes no room.
#[derive(Clone, Copy)]
struct Link(NonZeroUsize);

impl Link {
    fn to(index: usize) -> Self {
        Self(NonZeroUsize::MIN.saturating_add(index))
    }

    fn index(self) -> usize {
        self.0.get() - 1
    }
}

impl Place {
    fn alone(node: NodeId) -> Self {
        Self { node, next: None }
    }
}

// The first and the last node at one depth.
#[derive(Clone, Copy)]
struct Chain {
    first: Link,
    last: Link,
}

impl DirtyOrder {
    pub(super) fn clear(&mut self) {
        self.places.clear();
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
        if self.places.len() < 2 {
            self.first = self.places.first().map(|_| Link::to(0));
        } else {
            self.chain(store, parent_of);
        }
    }

    fn chain(&mut self, store: &SceneStore, parent_of: impl Fn(NodeId) -> Option<RecordId>) {
        let Self {
            places,
            first,
            chains,
        } = self;
        chains.clear();
        let mut depths = Depths::default();
        for index in 0..places.len() {
            let Some(parent) = parent_of(places[index].node) else {
                continue;
            };
            let depth = depths.of(store, parent);
            if chains.len() <= depth {
                chains.resize(depth + 1, None);
            }
            let link = Link::to(index);
            if let Some(chain) = &mut chains[depth] {
                places[chain.last.index()].next = Some(link);
                chain.last = link;
            } else {
                chains[depth] = Some(Chain {
                    first: link,
                    last: link,
                });
            }
        }
        *first = None;
        for chain in chains.iter().rev().flatten() {
            places[chain.last.index()].next = first.replace(chain.first);
        }
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = NodeId> {
        let place = |link: Link| self.places[link.index()];
        successors(self.first.map(place), move |last| last.next.map(place)).map(|place| place.node)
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
