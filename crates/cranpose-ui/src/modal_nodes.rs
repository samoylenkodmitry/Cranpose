//! The nodes that can take a window over, counted while an accessibility
//! client needs the modal walk, so the shell skips the walk while there are
//! none.
//!
//! Modality comes from the generic `.semantics` closure, which backs almost
//! every interactive node, so no node type can be ruled out without running
//! its closure. The count runs closures only for nodes whose semantics may
//! have changed, and only outside composition, where a closure's state reads
//! subscribe nothing.

use std::cell::{Cell, RefCell};

use cranpose_core::{ApplierHandle, MemoryApplier, Node, NodeId};
use cranpose_foundation::NodeCapabilities;
use smallvec::SmallVec;

use crate::{
    layout::BorrowedTree, subcompose_layout::SubcomposeLayoutNode, widgets::nodes::LayoutNode,
};

/// One app context's modal nodes.
#[derive(Default)]
pub(crate) struct ModalNodes {
    counting: Cell<bool>,
    /// Nodes whose reach was modal when last read.
    modal: RefCell<SmallVec<[NodeId; 2]>>,
    /// Nodes whose reach may have changed since the count was settled.
    changed: RefCell<Vec<NodeId>>,
}

impl ModalNodes {
    #[inline]
    pub(crate) fn note_mounted(&self, node: NodeId) {
        if self.counting.get() {
            self.note_mounted_counting(node);
        }
    }

    #[cold]
    #[inline(never)]
    fn note_mounted_counting(&self, node: NodeId) {
        self.changed.borrow_mut().push(node);
    }

    /// [`crate::render_state::AppContext::modal_node_may_be_live`] of the
    /// context that holds these nodes.
    pub(crate) fn may_be_live(&self, applier: &ApplierHandle<MemoryApplier>, count: bool) -> bool {
        if !count {
            self.set_counting(false);
            return true;
        }
        if self.counting.get() {
            self.settle(applier);
        } else {
            self.set_counting(true);
            let mut tree = BorrowedTree::of(applier);
            let mut ids = Vec::new();
            tree.for_each_node_mut(|node| ids.extend(modal_candidate_id(node)));
            for id in ids {
                self.mark(id, modal_at(&mut tree, id));
            }
        }
        !self.modal.borrow().is_empty()
    }

    fn set_counting(&self, counting: bool) {
        if self.counting.replace(counting) == counting {
            return;
        }
        crate::thread_state::cells(|cells| {
            let contexts = &cells.modal_counting_contexts;
            contexts.set(if counting {
                contexts.get() + 1
            } else {
                contexts.get().saturating_sub(1)
            });
        });
        self.modal.borrow_mut().clear();
        self.changed.borrow_mut().clear();
    }

    fn mark(&self, id: NodeId, modal: bool) {
        let mut ids = self.modal.borrow_mut();
        match (modal, ids.iter().position(|&known| known == id)) {
            (true, None) => ids.push(id),
            (false, Some(index)) => {
                ids.swap_remove(index);
            }
            _ => {}
        }
    }

    /// Reads the reach of every node queued since the last settle, and drops
    /// the modal nodes that left the applier. No borrow is held while a
    /// closure runs.
    fn settle(&self, applier: &ApplierHandle<MemoryApplier>) {
        let mut tree = BorrowedTree::of(applier);
        loop {
            let Some(id) = self.changed.borrow_mut().pop() else {
                break;
            };
            self.mark(id, modal_at(&mut tree, id));
        }
        let mut index = 0;
        loop {
            let Some(id) = self.modal.borrow().get(index).copied() else {
                break;
            };
            if modal_at(&mut tree, id) {
                index += 1;
            } else {
                self.modal.borrow_mut().swap_remove(index);
            }
        }
    }
}

/// Whether the node that `tree` holds under `id` is a modal layout node.
fn modal_at(tree: &mut BorrowedTree<'_>, id: NodeId) -> bool {
    tree.reach_of(id).is_some_and(|reach| reach.is_modal)
}

// The id of a layout node that could declare `is_modal`, or `None` for nodes
// whose known semantics reach is not modal (including nodes without semantics).
fn modal_candidate_id(node: &mut dyn Node) -> Option<NodeId> {
    let node = node.as_any_mut();
    if let Some(layout) = node.downcast_ref::<LayoutNode>() {
        let may_be_modal = layout
            .known_semantics_reach()
            .is_none_or(|reach| reach.is_modal);
        return may_be_modal.then(|| layout.node_id())?;
    }
    let subcompose = node.downcast_ref::<SubcomposeLayoutNode>()?;
    subcompose
        .modifier_capabilities()
        .contains(NodeCapabilities::SEMANTICS)
        .then(|| subcompose.id())?
}

impl Drop for ModalNodes {
    fn drop(&mut self) {
        self.set_counting(false);
    }
}

/// Queues `node` for the modal count after its semantics may have changed:
/// its modifiers synced, it was marked for semantics, or it was mounted.
pub(crate) fn reach_changed(node: Option<NodeId>) {
    let Some(node) = node else {
        return;
    };
    if crate::thread_state::cells(|cells| cells.modal_counting_contexts.get()) == 0 {
        return;
    }
    let _ = crate::render_state::with_current_modal_nodes(|nodes| {
        if nodes.counting.get() {
            nodes.changed.borrow_mut().push(node);
        }
    });
}

#[cfg(test)]
#[path = "tests/modal_nodes_tests.rs"]
mod tests;
