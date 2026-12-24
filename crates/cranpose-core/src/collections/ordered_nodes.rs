//! Values by node id for one pass over the few nodes it names: the nodes
//! come back in the order they were named, on every run alike, where a hash
//! map gives them in the order of a random seed.

use std::num::NonZeroU32;

use super::growth_slack::GrowthSlack;
use crate::NodeId;

/// Where a node lies among those an [`OrderedNodes`] holds, counted in the
/// order they came. An `Option` of it takes no more room than it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodePlace(NonZeroU32);

impl NodePlace {
    #[inline]
    fn of(index: usize) -> Self {
        u32::try_from(index)
            .ok()
            .and_then(|index| NonZeroU32::MIN.checked_add(index))
            .map(Self)
            .expect("fewer than 2^32 nodes")
    }

    #[inline]
    fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

/// Values by node id, in the order in which their nodes came.
///
/// A node is found by one multiply and mostly one read of a table that has
/// room for the nodes held alone: a node that a pass does not name takes no
/// room. Nodes leave all at once, with [`OrderedNodes::clear_for`].
///
/// ```
/// use cranpose_core::{NodeId, collections::ordered_nodes::OrderedNodes};
///
/// let mut nodes = OrderedNodes::default();
/// assert_eq!(nodes.add(NodeId(9), 1), None);
/// assert_eq!(nodes.add(NodeId(4), 5), None);
/// assert_eq!(nodes.add(NodeId(9), 7), Some(&mut 1));
/// assert_eq!(nodes.nodes().collect::<Vec<_>>(), [NodeId(9), NodeId(4)]);
/// assert_eq!(nodes.value(NodeId(4)), Some(&mut 5));
/// assert_eq!(nodes.value(NodeId(5)), None);
/// ```
#[derive(Clone)]
pub struct OrderedNodes<V> {
    entries: Vec<(NodeId, V)>,
    // The place of a node lies at the slot its id picks, or at the first
    // free one behind it.
    table: Vec<Option<NodePlace>>,
    // How many nodes the table takes before it is laid again.
    room: usize,
    // How far the product of an id and `SPREAD` moves down to a slot.
    shift: u32,
}

impl<V> Default for OrderedNodes<V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            table: Vec::new(),
            room: 0,
            shift: 0,
        }
    }
}

// 2^32 over the golden ratio: ids a fixed step apart, as those of the rows
// of a list, spread over the whole table.
const SPREAD: usize = 0x9e37_79b9;
const MIN_SLOTS: usize = 4;

impl<V> OrderedNodes<V> {
    /// How many nodes it holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds no node.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops every node and makes room to find `nodes` others.
    pub fn clear_for(&mut self, nodes: usize) {
        self.entries.clear();
        self.lay_table(nodes);
    }

    // An empty table with room for the places of `nodes` nodes.
    fn lay_table(&mut self, nodes: usize) {
        let slots = (nodes + nodes / 2).next_power_of_two().max(MIN_SLOTS);
        self.room = slots / 4 * 3;
        self.shift = u32::BITS - slots.trailing_zeros();
        self.table.clear();
        self.table.resize(slots, None);
    }

    // The place of `node`, or the slot that takes its place.
    #[inline]
    fn find(&self, node: NodeId) -> Result<NodePlace, usize> {
        let last = self.table.len().wrapping_sub(1);
        let mut slot = (node.0.wrapping_mul(SPREAD) >> self.shift) & last;
        while let Some(&Some(place)) = self.table.get(slot) {
            if self.entries[place.index()].0 == node {
                return Ok(place);
            }
            slot = (slot + 1) & last;
        }
        Err(slot)
    }

    /// The value of `node`, `None` when it was not named.
    #[inline]
    pub fn value(&mut self, node: NodeId) -> Option<&mut V> {
        let place = self.find(node).ok()?;
        Some(&mut self.entries[place.index()].1)
    }

    /// Names `node` with `value`, unless it was named before: it returns the
    /// value held then, and drops `value`.
    #[inline]
    pub fn add(&mut self, node: NodeId, value: V) -> Option<&mut V> {
        match self.find(node) {
            Ok(place) => Some(&mut self.entries[place.index()].1),
            Err(slot) => {
                let place = NodePlace::of(self.entries.len());
                self.entries.push((node, value));
                if self.entries.len() > self.room {
                    self.link_all();
                } else {
                    self.table[slot] = Some(place);
                }
                None
            }
        }
    }

    // Lays the table again for the nodes held.
    #[cold]
    #[inline(never)]
    fn link_all(&mut self) {
        self.lay_table(self.entries.len());
        for place in self.places() {
            if let Err(slot) = self.find(self.at(place).0) {
                self.table[slot] = Some(place);
            }
        }
    }

    /// The places of the nodes held now, in the order they came.
    #[inline]
    pub fn places(&self) -> impl DoubleEndedIterator<Item = NodePlace> + use<V> {
        (0..self.entries.len()).map(NodePlace::of)
    }

    /// The node at `place` and its value.
    #[inline]
    pub fn at(&self, place: NodePlace) -> (NodeId, &V) {
        let (node, value) = &self.entries[place.index()];
        (*node, value)
    }

    /// The node at `place` and its value, to change.
    #[inline]
    pub fn at_mut(&mut self, place: NodePlace) -> (NodeId, &mut V) {
        let (node, value) = &mut self.entries[place.index()];
        (*node, value)
    }

    /// The nodes in the order they came.
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.entries.iter().map(|&(node, _)| node)
    }

    /// The values in the order their nodes came.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().map(|(_, value)| value)
    }
}

impl<V> GrowthSlack for OrderedNodes<V> {
    fn trim_growth_slack(&mut self) {
        if self.is_empty() {
            self.table.clear();
            self.room = 0;
        } else {
            self.link_all();
        }
        self.entries.trim_growth_slack();
        self.table.trim_growth_slack();
    }
}
