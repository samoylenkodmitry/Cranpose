use cranpose_core::{NodeId, collections::growth_slack::GrowthSlack};

use super::MovedSceneNode;
use crate::noted_ids::NotedIds;

// A node of a list, by the id it is noted under.
pub(super) trait NotedNode: Copy {
    fn id(self) -> NodeId;
}

impl NotedNode for NodeId {
    fn id(self) -> NodeId {
        self
    }
}

impl NotedNode for MovedSceneNode {
    fn id(self) -> NodeId {
        self.node
    }
}

// A note names a node once per take. The scene's routing marks handle
// duplicates from a push without a note.
pub(super) struct NotedSceneNodes<T> {
    nodes: Vec<T>,
    noted: NotedIds,
}

impl<T> Default for NotedSceneNodes<T> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            noted: NotedIds::default(),
        }
    }
}

impl<T: NotedNode> NotedSceneNodes<T> {
    #[inline]
    pub(super) fn note(&mut self, node: T, take: u64) {
        if self.noted.note(node.id(), take) {
            self.nodes.push(node);
        }
    }

    pub(super) fn push(&mut self, node: T) {
        self.nodes.push(node);
    }

    pub(super) fn trim(&mut self, take: u64) {
        self.nodes.trim_growth_slack();
        self.noted.trim(take);
    }

    // Moves the nodes into `output`, dropping what `output` held.
    pub(super) fn take_into(&mut self, output: &mut Vec<T>) {
        let count = self.nodes.len();
        output.clear();
        // A quiet pass can return the previous pass's list. Keep the
        // larger empty list for the next layout.
        if count != 0 || output.capacity() > self.nodes.capacity() {
            std::mem::swap(&mut self.nodes, output);
        }
        trim_spare(&mut self.nodes, count);
    }

    pub(super) fn recycle(&mut self, nodes: &mut Vec<T>) {
        let count = nodes.len();
        nodes.clear();
        if self.nodes.is_empty() && self.nodes.capacity() < nodes.capacity() {
            trim_spare(nodes, count);
            std::mem::swap(&mut self.nodes, nodes);
        }
    }
}

fn trim_spare<T>(nodes: &mut Vec<T>, count: usize) {
    if nodes.capacity() > 4096 && count.saturating_mul(8) < nodes.capacity() {
        nodes.shrink_to(count.max(64));
    }
}
