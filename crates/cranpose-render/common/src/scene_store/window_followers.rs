// The nodes whose layers read where other nodes are in the window: an update
// reads their layers again once it published every window geometry, so they
// follow a node in the frame that moves it.

use cranpose_core::NodeId;

#[derive(Clone, Default)]
pub(crate) struct WindowFollowers {
    nodes: Vec<NodeId>,
}

impl WindowFollowers {
    pub(crate) fn note(&mut self, node: NodeId) {
        if !self.nodes.contains(&node) {
            self.nodes.push(node);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.nodes.clear();
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    // Keeps the followers `follows` keeps and hands each to `follow`.
    pub(crate) fn each_kept(
        &mut self,
        mut follows: impl FnMut(NodeId) -> bool,
        mut follow: impl FnMut(NodeId),
    ) {
        self.nodes.retain(|&node| {
            let kept = follows(node);
            if kept {
                follow(node);
            }
            kept
        });
    }
}
