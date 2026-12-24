//! The registry of an app's layout nodes: each node's parent and modifier
//! locals, through which a modifier chain resolves the locals its ancestors
//! provide.

use std::cell::RefCell;

use cranpose_core::{
    NodeId,
    collections::{
        id_pages::{IdPages, Vacant},
        map::HashMap,
    },
};
use cranpose_foundation::NodeCapabilities;

use super::LayoutNode;
use crate::modifier::{
    ModifierLocalSource, ModifierLocalToken, ModifierLocalsHandle, ResolvedModifierLocal,
};

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LayoutNodeRegistryDebugStats {
    pub(super) len: usize,
    pub(super) capacity: usize,
}

// A registered node's parent in one word: 0 is unregistered; 1 is a root with
// no parent; `id + 2` is a parent id.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct RegisteredParent(usize);

impl RegisteredParent {
    const UNREGISTERED: Self = Self(0);
    const ROOT: Self = Self(1);

    fn of(parent: Option<NodeId>) -> Self {
        match parent {
            None => Self::ROOT,
            Some(id) => Self(id.0.checked_add(2).expect("registered parent id overflow")),
        }
    }

    fn is_registered(self) -> bool {
        self != Self::UNREGISTERED
    }

    fn parent(self) -> Option<NodeId> {
        (self.0 >= 2).then(|| NodeId(self.0 - 2))
    }
}

impl Vacant for RegisteredParent {
    fn vacant() -> Self {
        Self::UNREGISTERED
    }

    fn is_vacant(&self) -> bool {
        *self == Self::UNREGISTERED
    }
}

// The parent of each registered node by node id: ids come from a counter,
// so the pages hold the nodes of a screen side by side. A page of 256 parents
// and a directory of 32 pages keep page allocations low on large screens while
// holding a small screen in 1–2 KiB. The modifier locals sit apart, for the
// few chains that hold any.
pub(crate) struct LayoutNodeRegistryState {
    parents: RefCell<IdPages<RegisteredParent, 256, 32>>,
    locals: RefCell<HashMap<NodeId, ModifierLocalsHandle>>,
    has_locals: std::cell::Cell<bool>,
}

impl LayoutNodeRegistryState {
    pub(crate) fn new() -> Self {
        Self {
            parents: RefCell::default(),
            locals: RefCell::default(),
            has_locals: std::cell::Cell::new(false),
        }
    }

    pub(crate) fn register(&self, id: NodeId, node: &LayoutNode) {
        self.parents
            .borrow_mut()
            .insert_held(id.0, RegisteredParent::of(node.parent()));
        let capabilities = node.modifier_child_capabilities();
        if self.has_locals.get() || capabilities.contains(NodeCapabilities::MODIFIER_LOCALS) {
            self.keep_locals(id, capabilities, node.modifier_locals_handle());
        }
    }

    fn unregister(&self, id: NodeId) {
        self.parents
            .borrow_mut()
            .update(id.0, |slot| *slot = RegisteredParent::UNREGISTERED);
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
        let registered = match self.parents.borrow_mut().entry_mut(id.0) {
            Some(slot) if slot.is_registered() => {
                *slot = RegisteredParent::of(parent);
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
        let parents = self.parents.borrow();
        LayoutNodeRegistryDebugStats {
            len: parents.occupied(),
            capacity: parents.capacity(),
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
            current = self
                .parents
                .borrow()
                .entry(node.0)
                .copied()
                .and_then(RegisteredParent::parent);
        }
        None
    }
}

#[cfg(test)]
pub(super) fn register_layout_node(
    id: NodeId,
    node: &LayoutNode,
) -> crate::render_state::AppContextId {
    let context = crate::render_state::require_current_app_context("layout node registry access");
    context.layout_node_registry.register(id, node);
    context.id()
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
