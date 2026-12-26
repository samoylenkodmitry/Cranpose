use std::{any::Any, rc::Rc};

use crate::{CallbackHolder, NodeId, RecomposeScope, SlotsHost};

// What the state keeps for one slot, found with one lookup: activating a
// kept slot reads all of it.
#[derive(Default)]
pub(super) struct SlotRecord {
    // The root nodes the slot's content composed, once it composed.
    pub(super) nodes: Option<Vec<NodeId>>,
    // The recompose scopes of the slot's content.
    pub(super) scopes: Option<Vec<RecomposeScope>>,
    // The slot is active: the last pass kept it, or the current one did.
    pub(super) live: bool,
    // The pass that activated the slot; zero once it left the active set.
    pub(super) active_pass: u64,
    // How many of the slot's nodes wait in the reuse pools.
    pub(super) reusable_nodes: usize,
    // The slot waits in the reuse pool and can be reactivated as it was.
    pub(super) exact_reactivation: bool,
    pub(super) content_type: Option<u64>,
    pub(super) composition: Option<Rc<SlotsHost>>,
    pub(super) callback: Option<CallbackHolder>,
    pub(super) capture_key: Option<RetainedCaptureKey>,
    // The content generation and owner epoch the slot last composed under.
    pub(super) composed_generation: Option<(u64, u64)>,
}

impl SlotRecord {
    // Whether a scope of the slot's content must run before the slot shows
    // what it composed: an invalid one, or one a deactivation left inactive.
    pub(super) fn has_stale_scopes(&self) -> bool {
        self.scopes
            .iter()
            .flatten()
            .any(|scope| scope.is_invalid() || !scope.is_active())
    }

    pub(super) fn has_invalid_scopes(&self) -> bool {
        self.scopes.iter().flatten().any(RecomposeScope::is_invalid)
    }

    // Whether the record holds nothing a later pass reads.
    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_none()
            && self.scopes.is_none()
            && !self.live
            && self.reusable_nodes == 0
            && !self.exact_reactivation
            && self.content_type.is_none()
            && self.composition.is_none()
            && self.callback.is_none()
            && self.capture_key.is_none()
            && self.composed_generation.is_none()
    }

    pub(super) fn remove_node(&mut self, node_id: NodeId) {
        if let Some(nodes) = self.nodes.as_mut() {
            nodes.retain(|candidate| *candidate != node_id);
            if nodes.is_empty() {
                self.nodes = None;
                self.scopes = None;
            }
        }
    }

    pub(super) fn take_transfer_parts(
        &mut self,
    ) -> (Option<Rc<SlotsHost>>, Option<CallbackHolder>, bool) {
        self.exact_reactivation = false;
        self.content_type = None;
        self.capture_key = None;
        self.composed_generation = None;
        let composition = self.composition.take();
        let callback = self.callback.take();
        (composition, callback, self.is_empty())
    }

    pub(super) fn install_transferred_node(
        &mut self,
        node_id: NodeId,
        composition: Option<Rc<SlotsHost>>,
        callback: Option<CallbackHolder>,
    ) -> Option<Rc<SlotsHost>> {
        let nodes = self.nodes.get_or_insert_default();
        if !nodes.contains(&node_id) {
            nodes.push(node_id);
        }
        self.capture_key = None;
        self.composed_generation = None;
        let displaced = if let Some(new_host) = composition {
            self.composition.replace(new_host).filter(|old| {
                self.composition
                    .as_ref()
                    .is_none_or(|cur| !Rc::ptr_eq(old, cur))
            })
        } else {
            None
        };
        if callback.is_some() {
            self.callback = callback;
        }
        displaced
    }
}

pub(super) struct RetainedCaptureKey {
    value: Box<dyn Any>,
    eq: fn(&dyn Any, &dyn Any) -> bool,
}

impl RetainedCaptureKey {
    pub(super) fn new<K: PartialEq + 'static>(key: K) -> Self {
        Self {
            value: Box::new(key),
            eq: retained_capture_key_eq::<K>,
        }
    }

    pub(super) fn matches<K: PartialEq + 'static>(&self, candidate: &K) -> bool {
        (self.eq)(self.value.as_ref(), candidate)
    }
}

fn retained_capture_key_eq<K: PartialEq + 'static>(stored: &dyn Any, candidate: &dyn Any) -> bool {
    match (stored.downcast_ref::<K>(), candidate.downcast_ref::<K>()) {
        (Some(stored), Some(candidate)) => stored == candidate,
        _ => false,
    }
}
