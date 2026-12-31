//! The registry of an app's layout nodes: each node's parent and modifier
//! locals, through which a modifier chain resolves the locals its ancestors
//! provide.

use std::{cell::RefCell, sync::OnceLock};

use cranpose_core::{
    NodeId,
    collections::{
        id_pages::{IdPages, Vacant},
        map::HashMap,
    },
};
use cranpose_foundation::NodeCapabilities;

use super::LayoutNode;
use crate::modifier::{ModifierLocalToken, ModifierLocalsHandle, ResolvedModifierLocal};

pub(crate) trait ModifierLocalsTable {
    fn insert(&mut self, id: NodeId, locals: ModifierLocalsHandle);
    fn remove_is_empty(&mut self, id: NodeId) -> bool;
    fn resolve(&self, id: NodeId, token: &ModifierLocalToken) -> Option<ResolvedModifierLocal>;
}

type NewLocalsTableFn = fn() -> Box<dyn ModifierLocalsTable>;

static NEW_LOCALS_TABLE: OnceLock<NewLocalsTableFn> = OnceLock::new();

pub(crate) fn register_locals_table_factory(factory: NewLocalsTableFn) {
    NEW_LOCALS_TABLE.get_or_init(|| factory);
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LayoutNodeRegistryDebugStats {
    pub(super) len: usize,
    pub(super) capacity: usize,
}

// A registered node's parent in 4 bytes: 0 is unregistered; 1 is a root with
// no parent; `2..=u32::MAX - 1` is `id + 2`; `u32::MAX` spills parent IDs
// `>= u32::MAX - 2` into `overflow_parents`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct RegisteredParent(u32);

const _: () = assert!(
    size_of::<RegisteredParent>() == 4,
    "RegisteredParent stays 4 B"
);

impl RegisteredParent {
    const UNREGISTERED: Self = Self(0);
    const ROOT: Self = Self(1);
    const OVERFLOW: Self = Self(u32::MAX);

    #[inline]
    fn of_node(id: NodeId) -> Option<Self> {
        if id.0 < (Self::OVERFLOW.0 - 2) as usize {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "id.0 is bounded below u32::MAX - 2"
            )]
            Some(Self((id.0 as u32) + 2))
        } else {
            None
        }
    }

    #[inline]
    fn of(parent: Option<NodeId>) -> Option<Self> {
        match parent {
            None => Some(Self::ROOT),
            Some(id) => Self::of_node(id),
        }
    }

    #[inline]
    fn is_registered(self) -> bool {
        self != Self::UNREGISTERED
    }

    #[inline]
    fn is_overflow(self) -> bool {
        self == Self::OVERFLOW
    }

    #[inline]
    fn inline_parent(self) -> Option<NodeId> {
        (self.0 >= 2 && self != Self::OVERFLOW).then(|| NodeId((self.0 - 2) as usize))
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
// so the pages hold the nodes of a screen side by side. A page of 256 4-byte
// parents (1 KiB) and a directory of 32 pages keep page allocations low on
// large screens while halving retained registry memory. The modifier locals
// and rare >32-bit parent ids sit apart.
pub(crate) struct LayoutNodeRegistryState {
    parents: RefCell<IdPages<RegisteredParent, 256, 32>>,
    overflow_parents: RefCell<HashMap<NodeId, NodeId>>,
    locals: RefCell<Option<Box<dyn ModifierLocalsTable>>>,
    has_locals: std::cell::Cell<bool>,
    has_overflow_parents: std::cell::Cell<bool>,
}

impl LayoutNodeRegistryState {
    pub(crate) fn new() -> Self {
        Self {
            parents: RefCell::default(),
            overflow_parents: RefCell::default(),
            locals: RefCell::new(None),
            has_locals: std::cell::Cell::new(false),
            has_overflow_parents: std::cell::Cell::new(false),
        }
    }

    #[inline]
    fn encode_parent(&self, id: NodeId, parent: Option<NodeId>) -> RegisteredParent {
        if let Some(encoded) = RegisteredParent::of(parent) {
            if self.has_overflow_parents.get() {
                self.remove_overflow_parent(id);
            }
            return encoded;
        }
        if let Some(parent_id) = parent {
            self.insert_overflow_parent(id, parent_id);
        }
        RegisteredParent::OVERFLOW
    }

    #[cold]
    #[inline(never)]
    fn insert_overflow_parent(&self, id: NodeId, parent: NodeId) {
        self.overflow_parents.borrow_mut().insert(id, parent);
        self.has_overflow_parents.set(true);
    }

    #[cold]
    #[inline(never)]
    fn remove_overflow_parent(&self, id: NodeId) {
        let mut overflow = self.overflow_parents.borrow_mut();
        overflow.remove(&id);
        if overflow.is_empty() {
            self.has_overflow_parents.set(false);
        }
    }

    fn store_parent(&self, id: NodeId, parent: Option<NodeId>) {
        let encoded = self.encode_parent(id, parent);
        self.parents.borrow_mut().insert_held(id.0, encoded);
    }

    pub(crate) fn register(&self, id: NodeId, node: &LayoutNode) {
        self.store_parent(id, node.parent());
        let capabilities = node.modifier_child_capabilities();
        if self.has_locals.get() || capabilities.contains(NodeCapabilities::MODIFIER_LOCALS) {
            self.keep_locals(id, capabilities, node.modifier_locals_handle());
        }
    }

    // Registers a freshly made node under `parent` whose chain holds no
    // modifier locals, skipping re-reading `node.parent()` and capabilities.
    #[inline]
    pub(crate) fn register_made_plain(&self, id: NodeId, parent: NodeId) {
        if !self.has_overflow_parents.get()
            && let Some(encoded) = RegisteredParent::of_node(parent)
        {
            self.parents.borrow_mut().insert_held(id.0, encoded);
        } else {
            self.register_made_plain_overflow(id, parent);
        }
        if self.has_locals.get() {
            self.keep_locals(id, NodeCapabilities::empty(), None);
        }
    }

    #[cold]
    #[inline(never)]
    fn register_made_plain_overflow(&self, id: NodeId, parent: NodeId) {
        self.store_parent(id, Some(parent));
    }

    fn unregister(&self, id: NodeId) {
        self.parents
            .borrow_mut()
            .update(id.0, |slot| *slot = RegisteredParent::UNREGISTERED);
        if self.has_overflow_parents.get() {
            self.remove_overflow_parent(id);
        }
        if self.has_locals.get() {
            let mut kept = self.locals.borrow_mut();
            if let Some(table) = kept.as_deref_mut()
                && table.remove_is_empty(id)
            {
                self.has_locals.set(false);
            }
        }
    }

    // Keeps the modifier locals of node `id` while its chain holds some.
    #[cold]
    #[inline(never)]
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
                if let Some(factory) = NEW_LOCALS_TABLE.get() {
                    let mut kept = self.locals.borrow_mut();
                    kept.get_or_insert_with(factory).insert(id, locals);
                    self.has_locals.set(true);
                }
            }
            None if self.has_locals.get() => {
                let mut kept = self.locals.borrow_mut();
                if let Some(table) = kept.as_deref_mut()
                    && table.remove_is_empty(id)
                {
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
        let registered = {
            let mut parents = self.parents.borrow_mut();
            match parents.entry_mut(id.0) {
                Some(slot) if slot.is_registered() => {
                    *slot = self.encode_parent(id, parent);
                    true
                }
                _ => false,
            }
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
            let resolved = self
                .locals
                .borrow()
                .as_deref()
                .and_then(|table| table.resolve(node, token));
            if resolved.is_some() {
                return resolved;
            }
            current = self
                .parents
                .borrow()
                .entry(node.0)
                .copied()
                .and_then(|entry| {
                    if entry.is_overflow() {
                        self.overflow_parents.borrow().get(&node).copied()
                    } else {
                        entry.inline_parent()
                    }
                });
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

#[cfg(test)]
#[path = "tests/layout_node_registry_tests.rs"]
mod tests;
