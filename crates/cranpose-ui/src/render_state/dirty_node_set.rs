use cranpose_core::{
    NodeId,
    collections::{growth_slack::GrowthSlack, ordered_nodes::OrderedNodes},
};

// What a node that waits for a layout pass needs of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutRepass {
    // Its modifiers place its content elsewhere, and everything measures as
    // before.
    Place,
    Measure,
}

// Nodes that wait for one pass, each once, in the order they were scheduled,
// with what each of them needs of it.
pub(super) struct DirtyNodeSet<V = ()> {
    nodes: OrderedNodes<V>,
}

impl<V> Default for DirtyNodeSet<V> {
    fn default() -> Self {
        Self {
            nodes: OrderedNodes::default(),
        }
    }
}

impl DirtyNodeSet {
    pub(super) fn schedule_repass(&mut self, node_id: NodeId) {
        self.nodes.add(node_id, ());
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "what only the layout repasses hold"
)]
impl DirtyNodeSet<LayoutRepass> {
    // A node that has to measure does so, whatever else it asks for.
    pub(super) fn schedule_layout(&mut self, node_id: NodeId, repass: LayoutRepass) {
        if let Some(held) = self.nodes.add(node_id, repass)
            && repass == LayoutRepass::Measure
        {
            *held = repass;
        }
    }

    // Takes the nodes that ask for no more than to place their content into
    // `placed`, and gives the others.
    pub(super) fn take_split(&mut self, placed: &mut Vec<NodeId>) -> Vec<NodeId> {
        let mut measured = Vec::new();
        for place in self.nodes.places() {
            match self.nodes.at(place) {
                (node, LayoutRepass::Place) => placed.push(node),
                (node, LayoutRepass::Measure) => measured.push(node),
            }
        }
        self.nodes.clear_for(self.nodes.len());
        measured
    }

    // Appends the nodes that measure again, sorted, to `nodes`; they stay in
    // the set.
    pub(super) fn append_measured_sorted(&self, nodes: &mut Vec<NodeId>) {
        let start = nodes.len();
        nodes.extend(
            self.nodes
                .places()
                .map(|place| self.nodes.at(place))
                .filter_map(|(node, repass)| (*repass == LayoutRepass::Measure).then_some(node)),
        );
        nodes[start..].sort_unstable();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "what the sets of all passes share"
)]
impl<V> DirtyNodeSet<V> {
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
