//! The registry of an app's layout nodes: each node's parent and modifier
//! locals, through which a modifier chain resolves the locals its ancestors
//! provide.

use std::cell::{Cell, RefCell};

use cranpose_core::{
    NodeId, PackedNodeId,
    collections::{
        id_pages::{IdPages, Vacant},
        map::HashMap,
    },
};
use cranpose_foundation::NodeCapabilities;

use super::{
    LayoutNode,
    parts_handle::{
        REGISTRY_BLOCK_LEN as BLOCK_LEN, REGISTRY_BLOCK_SHIFT as BLOCK_SHIFT,
        REGISTRY_BLOCKS_PER_PAGE as BLOCKS_PER_PAGE, REGISTRY_INLINE_PAGES as INLINE_PAGES,
        RegistryBlockMask as BlockMask,
    },
};
use crate::modifier::{
    ModifierLocalSource, ModifierLocalToken, ModifierLocalsHandle, ResolvedModifierLocal,
};

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LayoutNodeRegistryDebugStats {
    pub(super) len: usize,
    pub(super) capacity: usize,
}

// Consecutive node ids: each registered id keeps its optional parent in
// `PackedNodeId` (4 B) and its registration bit in `registered` (1 bit).
// Four 64-node blocks form one 256-node page (~4.16 B a node) on standard
// targets; `espidf` uses single 32-node blocks (132 B, align 4).
struct ParentBlock {
    parents: [PackedNodeId; BLOCK_LEN],
    registered: BlockMask,
}

impl ParentBlock {
    #[inline]
    fn split(id: NodeId) -> (usize, usize, BlockMask) {
        let slot = id.0 & (BLOCK_LEN - 1);
        (id.0 >> BLOCK_SHIFT, slot, (1 as BlockMask) << slot)
    }
}

impl Vacant for ParentBlock {
    fn vacant() -> Self {
        Self {
            parents: [PackedNodeId::NONE; BLOCK_LEN],
            registered: 0,
        }
    }

    fn is_vacant(&self) -> bool {
        self.registered == 0
    }
}

// The parent of each registered node by node id: ids come from a counter,
// so the pages hold the nodes of a screen side by side. Four 64-node blocks
// make a page of 256 parents, and a directory of 32 pages keeps page
// allocations low on large screens while holding a small screen in ~1 KiB.
// The modifier locals sit apart, for the few chains that hold any.
pub(crate) struct LayoutNodeRegistryState {
    parents: RefCell<IdPages<ParentBlock, BLOCKS_PER_PAGE, INLINE_PAGES>>,
    registered_count: Cell<usize>,
    locals: RefCell<HashMap<NodeId, ModifierLocalsHandle>>,
    has_locals: Cell<bool>,
}

impl LayoutNodeRegistryState {
    pub(crate) fn new() -> Self {
        Self {
            parents: RefCell::default(),
            registered_count: Cell::new(0),
            locals: RefCell::default(),
            has_locals: Cell::new(false),
        }
    }

    fn register(&self, id: NodeId, node: &LayoutNode) {
        let (block_id, slot, bit) = ParentBlock::split(id);
        let parent = PackedNodeId::new(node.parent());
        let mut added = false;
        let mut parents = self.parents.borrow_mut();
        if let Some(block) = parents.entry_mut(block_id)
            && block.registered != 0
        {
            added = (block.registered & bit) == 0;
            block.registered |= bit;
            block.parents[slot] = parent;
        } else {
            parents.update(block_id, |block| {
                added = (block.registered & bit) == 0;
                block.registered |= bit;
                block.parents[slot] = parent;
            });
        }
        drop(parents);
        if added {
            self.registered_count.set(self.registered_count.get() + 1);
        }
        let capabilities = node.modifier_child_capabilities();
        if self.has_locals.get() || capabilities.contains(NodeCapabilities::MODIFIER_LOCALS) {
            self.keep_locals(id, capabilities, node.modifier_locals_handle());
        }
    }

    fn unregister(&self, id: NodeId) {
        let (block_id, slot, bit) = ParentBlock::split(id);
        let mut removed = false;
        let mut emptied_block = false;
        let mut parents = self.parents.borrow_mut();
        if let Some(block) = parents.entry_mut(block_id)
            && (block.registered & bit) != 0
        {
            removed = true;
            if block.registered == bit {
                emptied_block = true;
            } else {
                block.registered &= !bit;
                block.parents[slot] = PackedNodeId::NONE;
            }
        }
        if emptied_block {
            parents.update(block_id, |block| {
                block.registered &= !bit;
                block.parents[slot] = PackedNodeId::NONE;
            });
        }
        drop(parents);
        if removed {
            self.registered_count
                .set(self.registered_count.get().saturating_sub(1));
        }
        if self.has_locals.get() {
            let mut kept = self.locals.borrow_mut();
            kept.remove(&id);
            if kept.is_empty() {
                self.has_locals.set(false);
            }
        }
    }

    // Keeps the modifier locals of node `id` while its chain holds some.
    fn keep_locals(
        &self,
        id: NodeId,
        capabilities: NodeCapabilities,
        modifier_locals: Option<ModifierLocalsHandle>,
    ) {
        let held =
            modifier_locals.filter(|_| capabilities.contains(NodeCapabilities::MODIFIER_LOCALS));
        match held {
            Some(locals) => {
                self.locals.borrow_mut().insert(id, locals);
                self.has_locals.set(true);
            }
            None if self.has_locals.get() => {
                let mut kept = self.locals.borrow_mut();
                kept.remove(&id);
                if kept.is_empty() {
                    self.has_locals.set(false);
                }
            }
            None => {}
        }
    }

    pub(super) fn update_entry(
        &self,
        id: NodeId,
        parent: Option<NodeId>,
        modifier_child_capabilities: NodeCapabilities,
        modifier_locals: Option<ModifierLocalsHandle>,
    ) {
        let (block_id, slot, bit) = ParentBlock::split(id);
        let registered = match self.parents.borrow_mut().entry_mut(block_id) {
            Some(block) if (block.registered & bit) != 0 => {
                block.parents[slot] = PackedNodeId::new(parent);
                true
            }
            _ => false,
        };
        if registered {
            self.keep_locals(id, modifier_child_capabilities, modifier_locals);
        }
    }

    #[cfg(test)]
    fn stats(&self) -> LayoutNodeRegistryDebugStats {
        LayoutNodeRegistryDebugStats {
            len: self.registered_count.get(),
            capacity: self.parents.borrow().capacity() * BLOCK_LEN,
        }
    }

    fn resolve_modifier_local_from_parent_chain(
        &self,
        start: Option<NodeId>,
        token: &ModifierLocalToken,
    ) -> Option<ResolvedModifierLocal> {
        if !self.has_locals.get() {
            return None;
        }
        let mut current = start;
        while let Some(node) = current {
            let locals = self.locals.borrow().get(&node).cloned();
            let resolved = locals
                .and_then(|locals| locals.borrow().resolve(token))
                .map(|value| value.with_source(ModifierLocalSource::Ancestor));
            if resolved.is_some() {
                return resolved;
            }
            let (block_id, slot, bit) = ParentBlock::split(node);
            current = self
                .parents
                .borrow()
                .entry(block_id)
                .filter(|block| (block.registered & bit) != 0)
                .and_then(|block| block.parents[slot].get());
        }
        None
    }
}

pub(super) fn register_layout_node(
    id: NodeId,
    node: &LayoutNode,
) -> crate::render_state::AppContextId {
    crate::render_state::with_current_layout_node_registry(|registry| registry.register(id, node))
}

pub(super) fn unregister_layout_node(
    owner_context_id: crate::render_state::AppContextId,
    id: NodeId,
) {
    let _ = crate::render_state::with_layout_node_registry_by_app_context(
        owner_context_id,
        |registry| registry.unregister(id),
    );
    crate::render_state::measure_reads::forget(owner_context_id, id);
}

#[cfg(test)]
pub(super) fn layout_node_registry_stats() -> LayoutNodeRegistryDebugStats {
    crate::render_state::with_layout_node_registry(LayoutNodeRegistryState::stats)
}

pub(super) fn resolve_modifier_local_from_parent_chain(
    start: Option<NodeId>,
    token: &ModifierLocalToken,
) -> Option<ResolvedModifierLocal> {
    crate::render_state::with_layout_node_registry(|registry| {
        registry.resolve_modifier_local_from_parent_chain(start, token)
    })
}
