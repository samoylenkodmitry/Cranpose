use super::MemoryApplier;
use crate::{Node, NodeId};

/// A node taken out of its [`MemoryApplier`] while a reader works on it and on the rest of the
/// tree at once: the applier serves every other node meanwhile, and the lent one reads as
/// missing. Dropping it puts the node back, also when a panic unwinds through it.
pub struct LentNode<'a> {
    applier: &'a mut MemoryApplier,
    place: Place,
    // always present until `drop` puts it back
    node: Option<Box<dyn Node>>,
}

#[derive(Clone, Copy)]
enum Place {
    Dense(usize),
    High(NodeId),
}

impl<'a> LentNode<'a> {
    #[inline]
    pub(super) fn take(applier: &'a mut MemoryApplier, id: NodeId) -> Option<Self> {
        let (place, node) = match applier.resolve_node_index(id) {
            Some(slot) => (
                Place::Dense(slot),
                applier.state.nodes.get_mut(slot)?.take()?,
            ),
            None => (
                Place::High(id),
                applier.state.high_ids.get_mut(&id)?.node.take()?,
            ),
        };
        Some(Self {
            applier,
            place,
            node: Some(node),
        })
    }

    /// The lent node, and the applier that serves the other nodes while it is lent.
    #[inline]
    pub fn parts(&mut self) -> (&mut dyn Node, &mut MemoryApplier) {
        let node = self
            .node
            .as_deref_mut()
            .expect("a lent node stays in hand until it is dropped");
        (node, &mut *self.applier)
    }
}

impl Drop for LentNode<'_> {
    #[inline]
    fn drop(&mut self) {
        let Some(node) = self.node.take() else {
            return;
        };
        if let Place::Dense(slot) = self.place
            && let Some(held @ None) = self.applier.state.nodes.get_mut(slot)
        {
            *held = Some(node);
            return;
        }
        put_back_elsewhere(self.applier, self.place, node);
    }
}

// Puts `node` back into a high id's slot; a slot that the reader filled
// meanwhile keeps what it holds, and `node` drops.
#[cold]
#[inline(never)]
fn put_back_elsewhere(applier: &mut MemoryApplier, place: Place, node: Box<dyn Node>) {
    let Place::High(id) = place else {
        return;
    };
    if let Some(slot) = applier.state.high_ids.get_mut(&id)
        && slot.node.is_none()
    {
        slot.node = Some(node);
    }
}
