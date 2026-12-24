use cranpose_core::{
    NodeId,
    collections::{growth_slack::GrowthSlack, ordered_nodes::OrderedNodes},
};

// Nodes that wait for one pass, each once, in the order they were scheduled.
#[derive(Default)]
pub(super) struct DirtyNodeSet {
    nodes: OrderedNodes<()>,
}

impl DirtyNodeSet {
    pub(super) fn schedule_repass(&mut self, node_id: NodeId) {
        self.nodes.add(node_id, ());
    }

    pub(super) fn has_pending_repass(&self) -> bool {
        !self.nodes.is_empty()
    }

    #[inline]
    pub(super) fn take_dirty_nodes(&mut self) -> Vec<NodeId> {
        let mut nodes = Vec::new();
        self.append_taken(&mut nodes);
        nodes
    }

    #[inline]
    pub(super) fn take_dirty_nodes_into(&mut self, output: &mut Vec<NodeId>) {
        output.clear();
        self.append_taken(output);
    }

    // Takes the nodes and appends them to `nodes`. Most frames take sets that
    // are empty.
    #[inline]
    pub(super) fn append_taken(&mut self, nodes: &mut Vec<NodeId>) {
        if !self.nodes.is_empty() {
            self.append_some(nodes);
        }
    }

    // The next pass is likely to name as many nodes: they have room to be
    // found.
    #[inline(never)]
    fn append_some(&mut self, nodes: &mut Vec<NodeId>) {
        nodes.extend(self.nodes.nodes());
        self.nodes.clear_for(self.nodes.len());
    }

    // Gives back the room a burst of nodes took.
    pub(super) fn trim(&mut self) {
        self.nodes.trim_growth_slack();
    }

    // Appends the nodes, sorted, to `nodes`; they stay in the set.
    pub(super) fn append_sorted(&self, nodes: &mut Vec<NodeId>) {
        let start = nodes.len();
        nodes.extend(self.nodes.nodes());
        nodes[start..].sort_unstable();
    }
}
