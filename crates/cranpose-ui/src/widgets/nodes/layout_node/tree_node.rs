use std::any::TypeId;

use cranpose_core::{Node, NodeId};
use smallvec::SmallVec;

use super::{LayoutEnvironment, LayoutNode, ModifierChainHandle, unregister_layout_node};
use crate::widgets::nodes::node_pool_limit::{KEPT_CHILD_ROOM, node_pool_limit};

impl Node for LayoutNode {
    fn mount(&mut self) {
        self.modifier_chain.remount(self.id.get());
        crate::modal_nodes::reach_changed(self.id.get());
    }

    fn unmount(&mut self) {
        self.modifier_chain.chain_mut().detach_nodes();
    }

    fn set_node_id(&mut self, id: NodeId) {
        Self::set_node_id(self, id);
    }

    fn mount_under(&mut self, parent: NodeId, id: NodeId) {
        self.mount_under_made_parent(parent, id);
        Node::mount(self);
    }

    fn insert_child(&mut self, child: NodeId) -> bool {
        if self.children.contains(child) {
            return false;
        }
        self.children.push(child);
        self.parts.clear_cache();
        self.mark_needs_measure();
        self.note_semantics_layout_change();
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        // A child is listed once, and a child sync removes children from
        // the last: the search from the end finds it at once.
        let at = self.children.iter().rposition(|id| id == child);
        let removed = at.map(|at| self.children.remove(at)).is_some();
        if removed {
            self.parts.clear_cache();
            self.mark_needs_measure();
            self.note_semantics_layout_change();
        }
        removed
    }

    fn move_child(&mut self, from: usize, to: usize) {
        if from == to || from >= self.children.len() {
            return;
        }
        let child = self.children.remove(from);
        let target = to.min(self.children.len());
        self.children.insert(target, child);
        self.parts.clear_cache();
        self.mark_needs_measure();
        self.note_semantics_layout_change();
    }

    fn update_children(&mut self, children: &[NodeId]) {
        self.children.clear();
        self.children.extend_from_slice(children);
        self.parts.clear_cache();
        self.mark_needs_measure();
        self.note_semantics_layout_change();
    }

    fn collect_children_into(&self, out: &mut SmallVec<[NodeId; 8]>) {
        out.clear();
        self.children.extend_into_smallvec(out);
    }

    fn for_each_child(&self, f: &mut dyn FnMut(NodeId)) {
        for child in &self.children {
            f(child);
        }
    }

    fn owned_child_index(&self, child: NodeId) -> Option<usize> {
        self.children.iter().position(|id| id == child)
    }

    fn on_attached_to_parent(&mut self, parent: NodeId) {
        self.set_parent(parent);
    }

    fn on_removed_from_parent(&mut self) {
        self.clear_parent();
    }

    fn parent(&self) -> Option<NodeId> {
        self.parent.get()
    }

    fn mark_needs_layout(&self) {
        Self::mark_needs_layout(self);
    }

    fn needs_layout(&self) -> bool {
        Self::needs_layout(self)
    }

    fn mark_needs_measure(&self) {
        Self::mark_needs_measure(self);
    }

    fn needs_measure(&self) -> bool {
        Self::needs_measure(self)
    }

    fn mark_descendant_needs_layout(&self, measure: bool) {
        self.parts.cache().mark_descendant_needs_layout(measure);
    }

    fn descendant_needs_layout(&self) -> bool {
        self.parts.cache().dirt().descendant.layout
    }

    fn is_virtual(&self) -> bool {
        self.flag(super::FLAG_IS_VIRTUAL)
    }

    fn descendant_needs_measure(&self) -> bool {
        self.parts.cache().dirt().descendant.measure
    }

    fn mark_needs_semantics(&self) {
        self.set_flag(super::FLAG_NEEDS_SEMANTICS, true);
        self.forget_semantics_reach();
    }

    fn mark_descendant_needs_semantics(&self) {
        self.set_flag(super::FLAG_DESCENDANT_NEEDS_SEMANTICS, true);
    }

    fn needs_semantics(&self) -> bool {
        Self::needs_semantics(self)
    }

    fn set_parent_for_bubbling(&mut self, parent: NodeId) {
        if self.parent.get().is_none() {
            self.parent.set(Some(parent));
            self.bubbling_parent_only.set(true);
        }
    }

    fn recycle_key(&self) -> Option<TypeId> {
        Some(TypeId::of::<Self>())
    }

    fn recycle_pool_limit(&self) -> Option<usize> {
        node_pool_limit()
    }

    // The node leaves the tree whole: it lets go of what a drop would let go
    // of and keeps the room of its parts and its lists for the node that
    // takes its place.
    fn prepare_for_recycle(&mut self) {
        let Self {
            parts,
            children,
            flags,
            semantics_reach,
            density_id: _,
            owner_context_id,
            bubbling_parent_only,
            id,
            parent,
            modifier_slices,
            modifier_chain,
            #[cfg(feature = "inspection")]
                source_trace: _,
        } = self;
        if let (Some(id), Some(owner_context_id)) = (id.replace(None), owner_context_id.take()) {
            unregister_layout_node(owner_context_id, id);
        }
        parts.release_for_recycle();
        if children.capacity() > KEPT_CHILD_ROOM {
            *children = crate::widgets::nodes::NodeChildren::Empty;
        } else {
            children.clear();
        }
        *modifier_chain = ModifierChainHandle::detached(LayoutEnvironment::default().direction);
        *modifier_slices = crate::modifier::SlicesStorage::default();
        parent.set(None);
        bubbling_parent_only.set(false);
        semantics_reach.set(super::PackedSemanticsReach::NONE);
        flags.set((flags.get() & super::FLAG_IS_VIRTUAL) | super::FLAG_SLICES_STALE);
    }

    fn rehouse_for_recycle(&self) -> Option<Box<dyn Node>> {
        // The box comes first, so the shell is made in it.
        Some(Box::write(
            Box::new_uninit(),
            Self::new_recycled_shell(self.flag(super::FLAG_IS_VIRTUAL)),
        ))
    }

    fn rehouse_for_live_compaction(&mut self) -> Option<Box<dyn Node>> {
        // The whole node moves into the new box. Its modifier nodes keep
        // what the user is doing with it, such as a focus, a held press or an
        // IME composition, and its caches and registry entry stay true for
        // it. Only its child list, which a spike of children may have grown,
        // is cut to size. The shell left behind has no id to unregister.
        let mut node = std::mem::replace(
            self,
            Self::new_recycled_shell(self.flag(super::FLAG_IS_VIRTUAL)),
        );
        node.children.shrink_to_fit();
        Some(Box::new(node))
    }

    fn shrink_for_live_compaction(&mut self) {
        self.children.shrink_to_fit();
    }
}
