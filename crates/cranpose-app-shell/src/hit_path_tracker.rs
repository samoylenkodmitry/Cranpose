use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_foundation::{
    PointerButtons, PointerEvent, PointerId, gesture_constants::LONG_PRESS_TIMEOUT_NANOS,
};

pub(crate) struct HitPathTracker {
    paths: HashMap<PointerId, Vec<Vec<NodeId>>>,
    // When a pointer with a button down last sent an event, on the frame clock.
    acted_at: u64,
}

impl HitPathTracker {
    pub(crate) fn new() -> Self {
        Self {
            paths: HashMap::default(),
            acted_at: 0,
        }
    }

    pub(crate) fn add_hit_path(&mut self, pointer: PointerId, capture_paths: Vec<Vec<NodeId>>) {
        if capture_paths.is_empty() {
            self.paths.remove(&pointer);
        } else {
            self.paths.insert(pointer, capture_paths);
        }
    }

    pub(crate) fn get_path(&self, pointer: PointerId) -> Option<&[Vec<NodeId>]> {
        self.paths.get(&pointer).map(Vec::as_slice)
    }

    pub(crate) fn dispatch_order(&self, pointer: PointerId) -> Option<Vec<NodeId>> {
        self.get_path(pointer).map(dispatch_order_for_paths)
    }

    pub(crate) fn remove_path(&mut self, pointer: PointerId) -> Option<Vec<Vec<NodeId>>> {
        self.paths.remove(&pointer)
    }

    pub(crate) fn has_path(&self, pointer: PointerId) -> bool {
        self.paths.contains_key(&pointer)
    }

    pub(crate) fn clear(&mut self) {
        self.paths.clear();
    }

    pub(crate) fn note_event(&mut self, event: &PointerEvent) {
        if event.buttons != PointerButtons::NONE
            && let Some(at) = event.animation_time_nanos
        {
            self.acted_at = at;
        }
    }

    // Whether the pointers that hold a gesture sent nothing for as long as a
    // long press takes, at the frame of `frame_time`.
    pub(crate) fn rests(&self, frame_time: u64) -> bool {
        frame_time.saturating_sub(self.acted_at) >= LONG_PRESS_TIMEOUT_NANOS
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

impl Default for HitPathTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct DispatchNode {
    children: Vec<NodeId>,
}

pub(crate) fn dispatch_order_for_paths(paths: &[Vec<NodeId>]) -> Vec<NodeId> {
    fn push_unique(nodes: &mut Vec<NodeId>, node_id: NodeId) {
        if !nodes.contains(&node_id) {
            nodes.push(node_id);
        }
    }

    fn visit(node_id: NodeId, tree: &HashMap<NodeId, DispatchNode>, ordered: &mut Vec<NodeId>) {
        if let Some(node) = tree.get(&node_id) {
            for &child in &node.children {
                visit(child, tree, ordered);
            }
        }
        ordered.push(node_id);
    }

    let mut roots = Vec::new();
    let mut tree: HashMap<NodeId, DispatchNode> = HashMap::default();

    for path in paths {
        let mut parent = None;
        for node_id in path.iter().rev().copied() {
            tree.entry(node_id).or_default();
            if let Some(parent_id) = parent {
                let parent_node = tree.entry(parent_id).or_default();
                push_unique(&mut parent_node.children, node_id);
            } else {
                push_unique(&mut roots, node_id);
            }
            parent = Some(node_id);
        }
    }

    let mut ordered = Vec::new();
    for root in roots {
        visit(root, &tree, &mut ordered);
    }
    ordered
}

#[cfg(test)]
#[path = "tests/hit_path_tracker_tests.rs"]
mod tests;
