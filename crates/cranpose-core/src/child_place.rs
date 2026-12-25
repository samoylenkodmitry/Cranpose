use crate::{Applier, NodeId, child_sync::note_structural_move};

// Where a node goes among its parent's children. A neighbour names the place
// rather than an index: the commands that wait before the attach move the
// indexes, and the neighbours stay until the pass drops what left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ChildPlace {
    Last,
    First,
    Before(NodeId),
    After(NodeId),
}

impl ChildPlace {
    // Moves `child`, one of the children of `parent`, to this place. Returns
    // whether it was elsewhere. A child whose neighbour is no child of
    // `parent` stays where it is.
    pub(crate) fn take_by(self, applier: &mut dyn Applier, parent: NodeId, child: NodeId) -> bool {
        if self == Self::Last {
            return false;
        }
        let Ok(parent_node) = applier.get_mut(parent) else {
            return false;
        };
        let Some(from) = parent_node.owned_child_index(child) else {
            return false;
        };
        // The children after `from` move one place back first.
        let to = match self {
            Self::Last => None,
            Self::First => Some(0),
            Self::Before(next) => parent_node
                .owned_child_index(next)
                .map(|next| next - usize::from(from < next)),
            Self::After(previous) => parent_node
                .owned_child_index(previous)
                .map(|previous| previous + usize::from(from > previous)),
        };
        let Some(to) = to.filter(|&to| to != from) else {
            return false;
        };
        parent_node.move_child(from, to);
        note_structural_move(parent, from, to);
        applier.record_structural_change(parent);
        true
    }
}
