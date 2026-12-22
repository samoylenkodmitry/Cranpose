use cranpose_core::NodeId;
use smallvec::SmallVec;

use super::SubcomposeLayoutNode;

impl cranpose_core::Node for SubcomposeLayoutNode {
    fn mount(&mut self) {
        self.modifier_chain.remount(self.id.get());
        crate::modal_nodes::reach_changed(self.id.get());
    }

    fn unmount(&mut self) {
        self.modifier_chain.chain_mut().detach_nodes();
        if let Some(node_id) = self.id.get()
            && let Some(context) = crate::render_state::current_app_context()
        {
            context.measure_reads.forget(node_id);
        }
    }

    fn insert_child(&mut self, child: NodeId) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.children.contains(&child) {
            return false;
        }
        inner.children.push(child);
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        let mut inner = self.inner.borrow_mut();
        let at = inner.children.iter().rposition(|&id| id == child);
        at.map(|at| inner.children.remove(at)).is_some()
    }

    fn move_child(&mut self, from: usize, to: usize) {
        let mut inner = self.inner.borrow_mut();
        if from == to || from >= inner.children.len() {
            return;
        }
        let child = inner.children.remove(from);
        let target = to.min(inner.children.len());
        inner.children.insert(target, child);
    }

    fn update_children(&mut self, children: &[NodeId]) {
        let mut inner = self.inner.borrow_mut();
        inner.children.clear();
        inner.children.extend_from_slice(children);
    }

    fn keeps_own_children(&self) -> bool {
        true
    }

    fn collect_children_into(&self, out: &mut SmallVec<[NodeId; 8]>) {
        out.clear();
        self.with_active_children(|children| out.extend_from_slice(children));
    }

    fn collect_owned_children_into(&self, out: &mut SmallVec<[NodeId; 8]>) {
        out.clear();
        out.extend_from_slice(&self.inner.borrow().children);
    }

    fn owned_child_index(&self, child: NodeId) -> Option<usize> {
        self.inner
            .borrow()
            .children
            .iter()
            .position(|&id| id == child)
    }

    fn set_node_id(&mut self, id: NodeId) {
        let previous = self.id.replace(Some(id));
        self.inner.borrow_mut().node_id = Some(id);
        self.modifier_chain.move_to_node_later(previous, Some(id));
        // The slices carry the node's id; they are collected again.
        self.modifier_slices_snapshot.mark_stale();
    }

    fn on_attached_to_parent(&mut self, parent: NodeId) {
        if self.parent.get() != Some(parent) {
            self.parent.set(Some(parent));
            self.parts.detach_from_parent_record();
        }
    }

    fn on_removed_from_parent(&mut self) {
        self.parent.set(None);
        self.parts.detach_from_parent_record();
        self.inner.borrow().state.bump_content_generation();
    }

    fn parent(&self) -> Option<NodeId> {
        self.parent.get()
    }

    fn mark_needs_layout(&self) {
        self.parts
            .with(|parts, _| parts.cache().mark_needs_layout());
    }

    fn needs_layout(&self) -> bool {
        self.parts.with(|parts, _| parts.cache().dirt().layout)
    }

    crate::widgets::nodes::delegate_parts_dirt_methods!();

    fn mark_needs_semantics(&self) {
        self.needs_semantics.set(true);
        crate::modal_nodes::reach_changed(self.id.get());
    }

    fn mark_descendant_needs_semantics(&self) {
        self.needs_semantics.set(true);
    }

    fn needs_semantics(&self) -> bool {
        self.needs_semantics.get()
    }

    fn set_parent_for_bubbling(&mut self, parent: NodeId) {
        if self.parent.get().is_none() {
            self.parent.set(Some(parent));
        }
    }
}
