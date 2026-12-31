use std::any::TypeId;

use cranpose_core::{MemoryApplier, Node, NodeId, TypedNodes};
use cranpose_foundation::{
    InvalidationKind, ModifierInvalidation, ModifierInvalidations, NodeCapabilities,
};
use smallvec::SmallVec;

use super::{LayoutEnvironment, LayoutNode, ModifierChainHandle, unregister_layout_node};
use crate::{
    modifier::MountInvalidations,
    render_state::AppContext,
    widgets::nodes::node_pool_limit::{KEPT_CHILD_ROOM, node_pool_limit},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "node mount helpers live alongside the Node impl"
)]
impl LayoutNode {
    // Applies `invalidations`, which the chain of a node made under a parent
    // made with it asked for as the node took its id. Such a node needs
    // measure, draw and semantics as it is made, and the attach of its new
    // subtree's root carries layout dirt and a structural change above it:
    // only pointer input and focus have passes of their own to tell, and the
    // frame a draw to request.
    #[cold]
    #[inline(never)]
    fn dispatch_made_node_invalidations(
        &self,
        context: &AppContext,
        invalidations: &[ModifierInvalidation],
    ) {
        let caps = self.modifier_capabilities();
        for invalidation in invalidations {
            match invalidation.kind() {
                InvalidationKind::Draw => {
                    if caps.contains(NodeCapabilities::DRAW)
                        || invalidation.capabilities().contains(NodeCapabilities::DRAW)
                    {
                        context.note_render_invalidation();
                    }
                }
                InvalidationKind::PointerInput => {
                    if caps.contains(NodeCapabilities::POINTER_INPUT) {
                        self.request_pointer_pass();
                    }
                }
                InvalidationKind::Focus => {
                    if caps.contains(NodeCapabilities::FOCUS) {
                        self.request_focus_sync();
                    }
                }
                InvalidationKind::Layout | InvalidationKind::Semantics => {}
            }
        }
    }

    // Takes `id` and `parent` at once, as a node a pass made under a parent
    // it made takes them: the registry entry holds the parent from the
    // start, and the node joins the parent's children with no update of it.
    fn mount_under_made_parent(&mut self, parent: NodeId, id: NodeId) {
        self.parent.set_some(parent);
        if self.id.is_none() {
            let is_plain = !self.modifier_chain.chain().has_node_entries()
                && !self.modifier_chain.has_rare_state();
            if is_plain || self.modifier_chain.attach_made_single_text_node() {
                debug_assert!(
                    !self.is_bubbling_parent_only(),
                    "fresh layout node starts with bubbling_parent_only cleared"
                );
                self.id.set_some(id);
                if is_plain {
                    let caps = self.modifier_capabilities();
                    debug_assert!(
                        !caps.intersects(
                            NodeCapabilities::MODIFIER_LOCALS | NodeCapabilities::SEMANTICS
                        ),
                        "packed-only chain carries no modifier locals or semantics"
                    );
                    if caps.intersects(NodeCapabilities::DRAW) {
                        self.set_flag(super::FLAG_SLICES_STALE, true);
                    }
                    self.modifier_chain.attach_made_without_nodes();
                } else {
                    self.set_flag(super::FLAG_SLICES_STALE, true);
                }
                let Some(owner) = crate::thread_state::try_with(|state| {
                    let stack = state.app_context_stack.borrow();
                    let context = stack.last()?;
                    context.layout_node_registry.register_made_plain(id, parent);
                    if !is_plain {
                        context.note_render_invalidation();
                        context.modal_nodes.note_mounted(id);
                    }
                    Some(context.id())
                })
                .flatten() else {
                    crate::render_state::require_current_app_context_without_scope(
                        "layout node registry access",
                    );
                };
                self.owner_context_id.set(Some(owner));
                return;
            }
        }
        self.clear_bubbling_parent_only();
        let context =
            crate::render_state::require_current_app_context("layout node registry access");
        self.mount_under_made_parent_slow(id, &context);
    }

    #[cold]
    #[inline(never)]
    fn mount_under_made_parent_slow(&mut self, id: NodeId, context: &AppContext) {
        let invalidations = self.take_node_id_with_context(id, context, MountInvalidations::Made);
        debug_assert!(
            self.modifier_chain.chain().is_attached(),
            "mount_under_made_parent leaves the modifier chain attached"
        );
        if !invalidations.is_empty() {
            self.dispatch_made_node_invalidations(context, &invalidations);
        }
        if self
            .modifier_capabilities()
            .contains(NodeCapabilities::SEMANTICS)
        {
            context.modal_nodes.note_mounted(id);
        }
    }

    // Takes `id` as the node's id: the node registers under it and its chain
    // moves to it. Returns what the chain asks to invalidate for the move.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn take_node_id_with_context(
        &mut self,
        id: NodeId,
        context: &AppContext,
        mode: MountInvalidations,
    ) -> ModifierInvalidations {
        let previous = self.id.replace(Some(id));
        if let Some(existing) = previous {
            if let Some(owner_context_id) = self.owner_context_id.take() {
                unregister_layout_node(owner_context_id, existing);
            }
            self.parts.mark_modifier_and_parent_data_dirty();
        }
        // The new entry holds the node's parent, capabilities and modifier
        // locals as they are now.
        context.layout_node_registry.register(id, self);
        self.owner_context_id.set(Some(context.id()));

        // The slices carry the node's id; empty or pure non-draw packed chains
        // produce empty slices on a fresh node, so only nodes with slice work
        // or a previous id need collection.
        if previous.is_some()
            || self.modifier_chain.chain().has_node_entries()
            || self
                .modifier_capabilities()
                .intersects(NodeCapabilities::DRAW)
        {
            self.set_flag(super::FLAG_SLICES_STALE, true);
        }
        self.modifier_chain
            .move_to_node_on_mount(previous, id, mode)
    }

    fn note_children_changed(&mut self) {
        self.parts.clear_cache();
        self.parts.cache().mark_children_dirty();
        self.mark_needs_measure();
        self.note_semantics_layout_change();
    }
}

impl Node for LayoutNode {
    fn mount(&mut self) {
        self.modifier_chain.remount(self.id.get());
        self.parts.mark_modifier_and_parent_data_dirty();
        crate::modal_nodes::reach_changed(self.id.get());
    }

    fn unmount(&mut self) {
        self.modifier_chain.chain_mut().detach_nodes();
        self.parts.mark_modifier_and_parent_data_dirty();
    }

    fn set_node_id(&mut self, id: NodeId) {
        Self::set_node_id(self, id);
    }

    fn mount_under(&mut self, parent: NodeId, id: NodeId) {
        self.mount_under_made_parent(parent, id);
    }

    fn insert_child(&mut self, child: NodeId) -> bool {
        if self.children.contains(child) {
            return false;
        }
        self.children.push(child);
        self.note_children_changed();
        true
    }

    fn remove_child(&mut self, child: NodeId) -> bool {
        // A child is listed once, and a child sync removes children from
        // the last: the search from the end finds it at once.
        let at = self.children.iter().rposition(|id| id == child);
        let removed = at.map(|at| self.children.remove(at)).is_some();
        if removed {
            self.note_children_changed();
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
        self.note_children_changed();
    }

    fn update_children(&mut self, children: &[NodeId]) {
        self.children.replace_from_slice(children);
        self.note_children_changed();
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn join_made_children(&mut self, children: &[NodeId]) -> bool {
        self.children.set_fresh_from_slice(children);
        let cache = self.parts.cache();
        if !cache.is_plain_empty() {
            self.parts.clear_cache();
        }
        cache.mark_children_dirty();
        cache.mark_needs_measure();
        self.note_semantics_layout_change();
        true
    }

    fn bind_joined_made_children(&self, children: &[NodeId], applier: &MemoryApplier) {
        let Some(parent_id) = self.id.get() else {
            return;
        };
        let mut nodes = applier.typed_nodes::<Self>();
        let _: bool = self.bind_joined_made_children_typed(parent_id, children, &mut nodes);
    }

    fn bind_joined_made_children_typed(
        &self,
        parent_id: NodeId,
        children: &[NodeId],
        nodes: &mut TypedNodes<'_, Self>,
    ) -> bool {
        if children.is_empty() || Node::is_virtual(self) {
            return true;
        }
        let Ok(mut runtime_state) = self.parts.runtime_state().try_borrow_mut() else {
            return true;
        };
        if runtime_state.bind_fresh_made_children_in(parent_id, children, nodes) {
            let cache = self.parts.cache();
            cache.mark_has_children();
            cache.clear_children_dirty();
            return true;
        }
        false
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
        // A child that just joined is the last one.
        self.children.iter().rposition(|id| id == child)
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
            self.mark_bubbling_parent_only();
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
            id,
            parent,
            modifier_chain,
            #[cfg(feature = "inspection")]
                source_trace: _,
        } = self;
        let old_id = id.replace(None);
        if let (Some(id), Some(owner_context_id)) = (old_id, owner_context_id.take()) {
            unregister_layout_node(owner_context_id, id);
        }
        parts.release_for_recycle(old_id);
        if children.capacity() > KEPT_CHILD_ROOM {
            *children = crate::widgets::nodes::NodeChildren::Empty;
        } else {
            children.clear();
        }
        *modifier_chain =
            ModifierChainHandle::detached_unrevised(LayoutEnvironment::default().direction);
        parent.set(None);
        semantics_reach.set(super::PackedSemanticsReach::NONE);
        flags.set(flags.get() & super::FLAG_IS_VIRTUAL);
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
