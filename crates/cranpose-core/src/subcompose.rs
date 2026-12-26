//! State tracking for measure-time subcomposition.
//!
//! The [`SubcomposeState`] keeps book of which slots are active, which nodes can
//! be reused, and which precompositions need to be disposed. Reuse follows a
//! two-phase lookup: first [`SlotId`]s that match exactly are preferred. If no
//! exact match exists, the [`SlotReusePolicy`] is consulted to determine whether
//! a node produced for another slot is compatible with the requested slot.

use std::{fmt, rc::Rc};

use smallvec::SmallVec;

use crate::{
    CallbackHolder, NodeId, RecomposeScope, SlotTable, SlotsHost, collections::map::HashMap,
};

mod active_slots;
mod disposal;
mod node_owner;
mod reuse_pool;
mod slot_record;
mod slot_reuse_policy;

use active_slots::ActiveSlots;
pub use disposal::SubcomposeDisposal;
use node_owner::{NodeOwner, PoolReactivation, SlotReuseStatus};
use reuse_pool::ReusePool;
use slot_record::{RetainedCaptureKey, SlotRecord};
pub use slot_reuse_policy::{
    ContentTypeReusePolicy, DefaultSlotReusePolicy, SlotReusePolicy, TypedSlot,
};

/// One group of a slot table, for debugging: the group index, its call site key, its scope id and
/// the length of its subtree.
pub type DebugSlotGroup = (usize, crate::Key, Option<usize>, usize);

/// Identifier for a subcomposed slot.
///
/// This mirrors the `slotId` concept in Jetpack Compose where callers provide
/// stable identifiers for reusable children during measure-time composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotId(pub u64);

impl SlotId {
    /// Creates a slot id from `raw`.
    #[inline]
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the identifier as a number.
    #[inline]
    pub fn raw(self) -> u64 {
        self.0
    }
}

#[doc(hidden)]
pub struct ExactSlotActivation<'a> {
    pub nodes: &'a [NodeId],
    pub was_recycled: bool,
}

/// Tracks the state of nodes produced by subcomposition, enabling reuse between
/// measurement passes.
pub struct SubcomposeState {
    slots: HashMap<SlotId, SlotRecord>,
    node_owners: HashMap<NodeId, NodeOwner>,
    active: ActiveSlots,
    // The running pass, counted from one: a slot activated in it has it as
    // its `active_pass`.
    pass: u64,
    pool: ReusePool,
    precomposed_nodes: HashMap<SlotId, Vec<NodeId>>,
    pending_disposed_slot_hosts: Vec<Rc<SlotsHost>>,
    policy: Box<dyn SlotReusePolicy>,
    pub(crate) reusable_count: usize,
    pub(crate) precomposed_count: usize,
    last_slot_reused: Option<bool>,
    content_generation: std::cell::Cell<u64>,
    // The content generation from which slots compose under changed
    // static composition locals; zero while none changed.
    locals_generation: std::cell::Cell<u64>,
}

impl fmt::Debug for SubcomposeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubcomposeState")
            .field("slots_count", &self.slots.len())
            .field("node_owners", &self.node_owners)
            .field("active", &self.active)
            .field("reusable_by_type_count", &self.pool.type_count())
            .field("reusable_untyped_count", &self.pool.untyped_len())
            .field("precomposed_nodes", &self.precomposed_nodes)
            .field("reusable_count", &self.reusable_count)
            .field("precomposed_count", &self.precomposed_count)
            .finish()
    }
}

impl Default for SubcomposeState {
    fn default() -> Self {
        Self::new(Box::new(DefaultSlotReusePolicy))
    }
}

impl SubcomposeState {
    /// Creates a new [`SubcomposeState`] using the supplied reuse policy.
    pub fn new(policy: Box<dyn SlotReusePolicy>) -> Self {
        Self {
            slots: HashMap::default(),
            node_owners: HashMap::default(),
            active: ActiveSlots::default(),
            pass: 1,
            pool: ReusePool::new(),
            precomposed_nodes: HashMap::default(),
            pending_disposed_slot_hosts: Vec::new(),
            policy,
            reusable_count: 0,
            precomposed_count: 0,
            last_slot_reused: None,
            content_generation: std::cell::Cell::new(0),
            locals_generation: std::cell::Cell::new(0),
        }
    }

    /// Sets the policy used for future reuse decisions.
    pub fn set_policy(&mut self, policy: Box<dyn SlotReusePolicy>) {
        self.policy = policy;
    }

    /// Sets how many composed nodes the reusable pool keeps: `per_type` for each content type and
    /// `untyped` for nodes without one. Nodes over a limit are disposed.
    pub fn set_reusable_pool_limits(&mut self, per_type: usize, untyped: usize) {
        self.pool.set_limits(per_type, untyped);
    }

    fn record(&mut self, slot_id: SlotId) -> &mut SlotRecord {
        self.slots.entry(slot_id).or_default()
    }

    fn slot_nodes(&self, slot_id: SlotId) -> Option<&[NodeId]> {
        self.slots.get(&slot_id)?.nodes.as_deref()
    }

    fn typed_slot(&self, slot_id: SlotId) -> TypedSlot {
        TypedSlot {
            id: slot_id,
            content_type: self.get_content_type(slot_id),
        }
    }

    fn slot_active_in_pass(&self, slot_id: SlotId) -> bool {
        self.slots
            .get(&slot_id)
            .is_some_and(|record| record.active_pass == self.pass)
    }

    fn clear_exact_reactivation(&mut self, slot_id: SlotId) {
        if let Some(record) = self.slots.get_mut(&slot_id) {
            record.exact_reactivation = false;
        }
    }

    /// Registers a content type for a slot.
    ///
    /// Call this before subcomposing an item to enable content-type-aware slot reuse.
    pub fn register_content_type(&mut self, slot_id: SlotId, content_type: u64) {
        self.record(slot_id).content_type = Some(content_type);
    }

    /// Updates the content type for a slot, handling optional content types.
    ///
    /// If `content_type` is `Some(type)`, registers the type for the slot.
    /// If `content_type` is `None`, removes any previously registered type.
    /// This ensures stale types don't drive incorrect reuse.
    pub fn update_content_type(&mut self, slot_id: SlotId, content_type: Option<u64>) {
        match content_type {
            Some(content_type) => self.register_content_type(slot_id, content_type),
            None => {
                if let Some(record) = self.slots.get_mut(&slot_id) {
                    record.content_type = None;
                }
            }
        }
    }

    /// Returns the content type for a slot, if registered.
    pub fn get_content_type(&self, slot_id: SlotId) -> Option<u64> {
        self.slots.get(&slot_id)?.content_type
    }

    /// Returns the active slot that owns a registered root node.
    ///
    /// Descendants must be resolved to their slot root by the caller. Reusable
    /// and removed slots are excluded.
    pub fn active_slot_for_node(&self, node_id: NodeId) -> Option<SlotId> {
        match self.node_owners.get(&node_id) {
            Some(&NodeOwner::Active(slot)) => Some(slot),
            _ => None,
        }
    }

    /// Starts a new subcompose pass.
    ///
    /// Call this before subcomposing the current frame so the state can
    /// track which slots are active and dispose the inactive ones later.
    pub fn begin_pass(&mut self) {
        self.active.move_cursor(0);
        self.pass += 1;
    }

    /// Returns the current active slot cursor for the in-progress pass.
    pub fn active_slot_cursor(&self) -> usize {
        self.active.cursor()
    }

    /// Restores the active slot cursor for work that should not become part of
    /// the rendered active set, such as lazy-list prefetch measurement.
    pub fn restore_active_slot_cursor(&mut self, cursor: usize) {
        self.active.move_cursor(cursor);
    }

    /// Moves an active slot out of the rendered set and into the reusable pool.
    pub fn recycle_active_slot(&mut self, slot_id: SlotId) -> SubcomposeDisposal {
        self.recycle_active_slot_internal(slot_id, PoolReactivation::Standard)
    }

    /// Like `recycle_active_slot`, for a slot that was composed ahead of need. The slot can be
    /// reactivated as it was when its id is asked for again, unless its effects were forgotten.
    pub fn recycle_prefetched_active_slot(&mut self, slot_id: SlotId) -> SubcomposeDisposal {
        self.recycle_active_slot_internal(slot_id, PoolReactivation::Exact)
    }

    /// Recycles every active slot that `predicate` accepts and that the current pass has not used.
    /// Returns the nodes and slot hosts that were disposed.
    pub fn recycle_active_slots_where(
        &mut self,
        mut predicate: impl FnMut(SlotId) -> bool,
    ) -> SubcomposeDisposal {
        let (records, pass) = (&self.slots, self.pass);
        let mut slots: SmallVec<[SlotId; 16]> = SmallVec::new();
        self.active.retain_rest(|slot| {
            let stays = !predicate(slot)
                || records
                    .get(&slot)
                    .is_some_and(|record| record.active_pass == pass);
            if !stays {
                slots.push(slot);
            }
            stays
        });
        let mut disposed = SubcomposeDisposal::default();
        self.flush_pending_slot_hosts(&mut disposed);
        for slot in slots {
            self.move_slot_to_reusable(slot, PoolReactivation::Standard, &mut disposed);
            self.enforce_reusable_pool_limits(&mut disposed);
        }
        disposed
    }

    fn recycle_active_slot_internal(
        &mut self,
        slot_id: SlotId,
        mode: PoolReactivation,
    ) -> SubcomposeDisposal {
        let mut disposed = SubcomposeDisposal::default();
        self.flush_pending_slot_hosts(&mut disposed);
        if !self.active.remove(slot_id) {
            return disposed;
        }
        self.move_slot_to_reusable(slot_id, mode, &mut disposed);
        self.enforce_reusable_pool_limits(&mut disposed);
        disposed
    }

    /// Finishes a subcompose pass, disposing slots that were not used.
    #[inline]
    pub fn finish_pass(&mut self) -> SubcomposeDisposal {
        let mut disposed = self.dispose_or_reuse_starting_from_index(self.active.cursor());
        for (slot, node_id) in self.pool.end_pass() {
            self.dispose_reusable_node(slot, node_id, &mut disposed);
        }
        self.flush_pending_slot_hosts(&mut disposed);
        disposed
    }

    /// Returns the SlotsHost for the given slot ID, creating a new one if it doesn't exist.
    /// Each slot gets its own isolated slot table, avoiding cursor-based conflicts when
    /// items are subcomposed in different orders.
    pub fn get_or_create_slots(&mut self, slot_id: SlotId) -> Rc<SlotsHost> {
        Rc::clone(
            self.record(slot_id)
                .composition
                .get_or_insert_with(|| Rc::new(SlotsHost::new(SlotTable::new()))),
        )
    }

    /// Returns the latest callback holder for the given slot, creating one if needed.
    pub fn callback_holder(&mut self, slot_id: SlotId) -> CallbackHolder {
        self.record(slot_id)
            .callback
            .get_or_insert_with(CallbackHolder::default)
            .clone()
    }

    /// The root nodes of `slot_id` when it is the active slot at `position`
    /// in [`Self::active_slots`] and the next pass would activate it there
    /// as it is. A measure pass that keeps the slots of the last one checks
    /// them in that order without starting a pass.
    pub fn kept_slot_nodes_at(&self, position: usize, slot_id: SlotId) -> Option<&[NodeId]> {
        if self.active.as_slice().get(position) != Some(&slot_id) {
            return None;
        }
        let record = self.slots.get(&slot_id)?;
        if record.exact_reactivation || record.reusable_nodes > 0 || record.has_stale_scopes() {
            return None;
        }
        record.nodes.as_deref()
    }

    /// The active slots, in the order the last pass activated them.
    pub fn active_slots(&self) -> &[SlotId] {
        self.active.as_slice()
    }

    #[doc(hidden)]
    pub fn activate_current_active_slot(&mut self, slot_id: SlotId) -> Option<&[NodeId]> {
        if !self.activate_current_active_slot_at_cursor(slot_id) {
            return None;
        }
        self.slot_nodes(slot_id)
    }

    fn activate_current_active_slot_at_cursor(&mut self, slot_id: SlotId) -> bool {
        if !self.active.is_at_cursor(slot_id) {
            return false;
        }
        let pass = self.pass;
        let Some(record) = self.slots.get_mut(&slot_id) else {
            return false;
        };
        if record.active_pass == pass
            || record.exact_reactivation
            || record.reusable_nodes > 0
            || record.nodes.is_none()
            || record.has_stale_scopes()
        {
            return false;
        }
        record.live = true;
        record.active_pass = pass;
        self.last_slot_reused = Some(true);
        self.active.step();
        true
    }

    /// Whether precomposed nodes are waiting to be consumed for this slot.
    /// A pending precomposition means the retained mapping is about to be
    /// superseded, so clean-slot reuse must reject and compose.
    pub fn has_pending_precompositions(&self, slot_id: SlotId) -> bool {
        self.precomposed_count != 0 && self.precomposed_nodes.contains_key(&slot_id)
    }

    /// Whether the slot's stored capture key equals `key`. A missing key never
    /// matches: a slot must compose at least once under the key discipline
    /// before it may skip.
    pub fn retained_capture_key_matches<K: PartialEq + 'static>(
        &self,
        slot_id: SlotId,
        key: &K,
    ) -> bool {
        self.slots
            .get(&slot_id)
            .and_then(|record| record.capture_key.as_ref())
            .is_some_and(|retained| retained.matches(key))
    }

    /// Records the capture key the slot is being composed under.
    pub fn store_retained_capture_key<K: PartialEq + 'static>(&mut self, slot_id: SlotId, key: K) {
        self.record(slot_id).capture_key = Some(RetainedCaptureKey::new(key));
    }

    #[doc(hidden)]
    pub fn activate_exact_slot(&mut self, slot_id: SlotId) -> Option<ExactSlotActivation<'_>> {
        let was_recycled = if self.activate_current_active_slot_at_cursor(slot_id) {
            false
        } else {
            self.reactivate_exact_slot(slot_id)?
        };
        Some(ExactSlotActivation {
            nodes: self.slot_nodes(slot_id)?,
            was_recycled,
        })
    }

    // Activates `slot_id` as it was away from the cursor: active further on,
    // or waiting in the reuse pool to be reactivated as it was. Returns
    // whether it came from the pool.
    fn reactivate_exact_slot(&mut self, slot_id: SlotId) -> Option<bool> {
        let active_position = self.active.position(slot_id);
        let record = self.slots.get(&slot_id)?;
        if active_position.is_none() && !record.exact_reactivation || record.has_invalid_scopes() {
            return None;
        }
        let nodes: SmallVec<[NodeId; 4]> = record.nodes.as_deref()?.iter().copied().collect();
        if active_position.is_none() {
            for scope in record.scopes.iter().flatten() {
                scope.reactivate();
            }
            for &node in &nodes {
                if self.node_owners.get(&node) == Some(&NodeOwner::Reusable(slot_id)) {
                    let _: Option<SlotId> = self.pool.remove_node(node);
                    self.decrement_reusable_slot(slot_id);
                }
                self.node_owners.insert(node, NodeOwner::Active(slot_id));
            }
        }
        self.mark_slot_active(slot_id, SlotReuseStatus::Reused);
        Some(active_position.is_none())
    }

    /// Records that the nodes in `node_ids` are currently rendering the provided
    /// `slot_id`.
    pub fn register_active(
        &mut self,
        slot_id: SlotId,
        node_ids: &[NodeId],
        scopes: &[RecomposeScope],
    ) {
        for scope in scopes {
            scope.reactivate();
        }
        let record = self.slots.entry(slot_id).or_default();
        let reuse_status = if record.live || record.nodes.is_some() {
            SlotReuseStatus::Reused
        } else {
            SlotReuseStatus::Fresh
        };
        let current_nodes = record.nodes.as_deref().unwrap_or(&[]);
        let needs_node_update = !record.live || current_nodes != node_ids;
        let held_scopes = record.scopes.get_or_insert_default();
        held_scopes.clear();
        held_scopes.extend_from_slice(scopes);
        if needs_node_update {
            self.replace_slot_nodes(slot_id, node_ids);
        }
        self.mark_slot_active(slot_id, reuse_status);
    }

    #[inline]
    fn flush_pending_slot_hosts(&mut self, disposed: &mut SubcomposeDisposal) {
        if !self.pending_disposed_slot_hosts.is_empty() {
            disposed
                .slot_hosts
                .append(&mut self.pending_disposed_slot_hosts);
        }
    }

    fn prune_abandoned_slot(&mut self, slot_id: SlotId) {
        if let Some(host) = self.prune_slot_if_unused(slot_id) {
            self.pending_disposed_slot_hosts.push(host);
        }
    }

    fn detach_record_node(&mut self, slot_id: SlotId, node_id: NodeId) {
        if let Some(record) = self.slots.get_mut(&slot_id) {
            record.exact_reactivation = false;
            record.remove_node(node_id);
        }
    }

    #[cold]
    #[inline(never)]
    fn cleanup_detached_owner(
        &mut self,
        node_id: NodeId,
        previous: NodeOwner,
        keep_slot: Option<SlotId>,
    ) {
        let old_slot = previous.slot();
        match previous {
            NodeOwner::Active(_) | NodeOwner::Claimed(_) => {
                self.detach_record_node(old_slot, node_id);
            }
            NodeOwner::Reusable(_) => {
                let _: Option<SlotId> = self.pool.remove_node(node_id);
                self.decrement_reusable_slot(old_slot);
                self.detach_record_node(old_slot, node_id);
            }
            NodeOwner::Precomposed(_) => {
                if let Some(nodes) = self.precomposed_nodes.get_mut(&old_slot) {
                    nodes.retain(|candidate| *candidate != node_id);
                    if nodes.is_empty() {
                        self.precomposed_nodes.remove(&old_slot);
                    }
                }
                self.precomposed_count = self.precomposed_count.saturating_sub(1);
            }
        }
        if keep_slot != Some(old_slot) {
            self.prune_abandoned_slot(old_slot);
        }
    }

    fn release_slot_nodes(&mut self, slot_id: SlotId, nodes: &[NodeId]) {
        for &old_node in nodes {
            if let Some(previous) = self.node_owners.remove(&old_node) {
                debug_assert_eq!(
                    previous.slot(),
                    slot_id,
                    "slot {slot_id:?} held node {old_node:?} owned by {previous:?}",
                );
                if matches!(previous, NodeOwner::Reusable(_)) {
                    let _: Option<SlotId> = self.pool.remove_node(old_node);
                    self.decrement_reusable_slot(slot_id);
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn replace_slot_nodes(&mut self, slot_id: SlotId, node_ids: &[NodeId]) {
        if let Some(record) = self.slots.get(&slot_id)
            && record.reusable_nodes == 0
            && record.nodes.as_deref().unwrap_or(&[]) == node_ids
        {
            for &node in node_ids {
                if let Some(owner) = self.node_owners.get_mut(&node) {
                    *owner = NodeOwner::Active(slot_id);
                }
            }
            return;
        }
        let Some(mut reused_vec) = self
            .slots
            .get_mut(&slot_id)
            .map(|record| record.nodes.take().unwrap_or_default())
        else {
            return;
        };
        self.release_slot_nodes(slot_id, &reused_vec);
        reused_vec.clear();
        if reused_vec.capacity() < node_ids.len() {
            reused_vec.reserve_exact(node_ids.len());
        }
        for &node in node_ids {
            match self.node_owners.insert(node, NodeOwner::Active(slot_id)) {
                Some(NodeOwner::Active(owner)) if owner == slot_id => continue,
                Some(previous) => self.cleanup_detached_owner(node, previous, Some(slot_id)),
                None => {}
            }
            reused_vec.push(node);
        }
        if !reused_vec.is_empty()
            && let Some(record) = self.slots.get_mut(&slot_id)
        {
            record.nodes = Some(reused_vec);
        }
    }

    fn mark_slot_active(&mut self, slot_id: SlotId, reuse_status: SlotReuseStatus) {
        self.last_slot_reused = Some(reuse_status.as_bool());
        let pass = self.pass;
        let record = self.record(slot_id);
        record.live = true;
        record.active_pass = pass;
        record.exact_reactivation = false;

        self.active.place(slot_id);
    }

    /// Stores a precomposed node for the provided slot. Precomposed nodes stay
    /// detached from the tree until they are activated by `register_active`.
    pub fn register_precomposed(&mut self, slot_id: SlotId, node_id: NodeId) {
        match self
            .node_owners
            .insert(node_id, NodeOwner::Precomposed(slot_id))
        {
            Some(NodeOwner::Precomposed(owner)) if owner == slot_id => return,
            Some(previous) => self.cleanup_detached_owner(node_id, previous, Some(slot_id)),
            None => {}
        }
        self.precomposed_nodes
            .entry(slot_id)
            .or_default()
            .push(node_id);
        self.precomposed_count += 1;
    }

    fn decrement_reusable_slot(&mut self, slot_id: SlotId) {
        if let Some(record) = self.slots.get_mut(&slot_id) {
            record.reusable_nodes = record.reusable_nodes.saturating_sub(1);
        }
        self.reusable_count = self.reusable_count.saturating_sub(1);
    }

    /// Whether `slot_id` is composed and active: the last pass kept it, or
    /// the current one did.
    pub fn slot_is_active(&self, slot_id: SlotId) -> bool {
        self.slots.get(&slot_id).is_some_and(|record| record.live)
    }

    /// Whether `slot_id` still has a composition here: active, or kept in the
    /// reuse pool where it can be reactivated. A slot that is neither has
    /// been disposed, and nothing measured for it can be used again.
    pub fn slot_is_retained(&self, slot_id: SlotId) -> bool {
        self.slots
            .get(&slot_id)
            .is_some_and(|record| record.live || record.reusable_nodes > 0)
    }

    fn prune_slot_if_unused(&mut self, slot_id: SlotId) -> Option<Rc<SlotsHost>> {
        let record = self.slots.get(&slot_id)?;
        if record.live || record.nodes.is_some() || self.has_pending_precompositions(slot_id) {
            return None;
        }
        debug_assert_eq!(
            record.reusable_nodes, 0,
            "inactive slot {slot_id:?} without mapped nodes still counts reusable nodes",
        );
        self.slots
            .remove(&slot_id)
            .and_then(|record| record.composition)
    }

    /// Returns the node that previously rendered this slot, if it is still
    /// considered reusable, and whether it was REBOUND — taken from another
    /// slot, so its retained subtree is about to show different content. An
    /// exact-slot reactivation hands the same item its own subtree back and
    /// is not a rebinding.
    ///
    /// Lookup order:
    /// 1. Exact slot match in the appropriate pool (not a rebinding)
    /// 2. Any policy-compatible node from the same content-type pool
    /// 3. Fallback to untyped pool with policy compatibility check
    pub fn take_node_from_reusables(&mut self, slot_id: SlotId) -> Option<(NodeId, bool)> {
        if let Some(node_id) = self
            .slot_nodes(slot_id)
            .and_then(|nodes| nodes.first().copied())
        {
            if self.node_owners.get(&node_id) == Some(&NodeOwner::Reusable(slot_id)) {
                let _: Option<SlotId> = self.pool.remove_node(node_id);
                self.decrement_reusable_slot(slot_id);
                self.node_owners
                    .insert(node_id, NodeOwner::Claimed(slot_id));
            }
            self.clear_exact_reactivation(slot_id);
            return Some((node_id, false));
        }

        let requested = self.typed_slot(slot_id);
        let (pool, slots, policy) = (&mut self.pool, &self.slots, &self.policy);
        let accepts = |existing| reusable_for(slots, policy.as_ref(), existing, requested);
        // A typed slot falls back to the untyped queue.
        let (old_slot, node_id) = requested
            .content_type
            .and_then(|content_type| pool.take(Some(content_type), accepts))
            .or_else(|| pool.take(None, accepts))?;
        self.decrement_reusable_slot(old_slot);
        self.move_reusable_node_to_slot(node_id, old_slot, slot_id);
        Some((node_id, true))
    }

    fn move_reusable_node_to_slot(&mut self, node_id: NodeId, old_slot: SlotId, new_slot: SlotId) {
        let previous = self
            .node_owners
            .insert(node_id, NodeOwner::Claimed(new_slot));
        debug_assert_eq!(
            previous,
            Some(NodeOwner::Reusable(old_slot)),
            "pooled node {node_id:?} moved from {old_slot:?} had unexpected owner {previous:?}",
        );
        let _: Option<NodeOwner> = previous;
        if old_slot == new_slot {
            self.clear_exact_reactivation(new_slot);
            return;
        }

        let (composition, callback, remove_old) =
            self.slots
                .get_mut(&old_slot)
                .map_or((None, None, false), |record| {
                    record.remove_node(node_id);
                    record.take_transfer_parts()
                });
        if remove_old {
            let _: Option<SlotRecord> = self.slots.remove(&old_slot);
        }
        if let Some(displaced) =
            self.record(new_slot)
                .install_transferred_node(node_id, composition, callback)
        {
            self.pending_disposed_slot_hosts.push(displaced);
        }
    }

    /// Moves active slots starting from `start_index` to the reusable bucket.
    /// Returns the list of node ids that were DISPOSED (not just moved to reusable).
    /// Nodes past the pool's limits are disposed instead of cached.
    pub fn dispose_or_reuse_starting_from_index(
        &mut self,
        start_index: usize,
    ) -> SubcomposeDisposal {
        let mut disposed = SubcomposeDisposal::default();
        self.flush_pending_slot_hosts(&mut disposed);
        if start_index >= self.active_slots_count() {
            return disposed;
        }

        let retain = self
            .policy
            .get_slots_to_retain(&self.active.as_slice()[start_index..]);
        let mut retained = Vec::new();
        while let Some(slot) = self.active.pop_past(start_index) {
            if retain.contains(&slot) {
                retained.push(slot);
                continue;
            }
            self.move_slot_to_reusable(slot, PoolReactivation::Standard, &mut disposed);
        }
        self.active.extend(retained.into_iter().rev());

        self.enforce_reusable_pool_limits(&mut disposed);
        disposed
    }

    fn move_slot_to_reusable(
        &mut self,
        slot: SlotId,
        mode: PoolReactivation,
        disposed: &mut SubcomposeDisposal,
    ) {
        let Some(record) = self.slots.get_mut(&slot) else {
            return;
        };
        record.live = false;
        record.active_pass = 0;
        for scope in record.scopes.iter().flatten() {
            scope.deactivate();
        }
        let forgot_effects = record
            .composition
            .as_ref()
            .is_some_and(|host| host.forget_effects());

        let Some(nodes) = record.nodes.as_deref() else {
            record.exact_reactivation = false;
            if let Some(host) = self.prune_slot_if_unused(slot) {
                disposed.slot_hosts.push(host);
            }
            return;
        };
        debug_assert!(!nodes.is_empty(), "slot record nodes must not be Some([])");

        record.exact_reactivation = mode == PoolReactivation::Exact && !forgot_effects;
        let content_type = record.content_type;
        for &node in nodes {
            let previous = self.node_owners.insert(node, NodeOwner::Reusable(slot));
            debug_assert_eq!(
                previous,
                Some(NodeOwner::Active(slot)),
                "active slot {slot:?} recycled node {node:?} with unexpected owner {previous:?}",
            );
            let _: Option<NodeOwner> = previous;
        }
        record.reusable_nodes += nodes.len();
        self.reusable_count += nodes.len();
        self.pool.push(content_type, slot, nodes.iter().copied());
    }

    fn enforce_reusable_pool_limits(&mut self, disposed: &mut SubcomposeDisposal) {
        for (slot, node_id) in self.pool.take_excess() {
            self.dispose_reusable_node(slot, node_id, disposed);
        }
    }

    // Disposes `node_id`, which waited in a reuse pool for `slot`.
    fn dispose_reusable_node(
        &mut self,
        slot: SlotId,
        node_id: NodeId,
        disposed: &mut SubcomposeDisposal,
    ) {
        let is_owned_reusable = self.node_owners.get(&node_id) == Some(&NodeOwner::Reusable(slot));
        debug_assert!(
            is_owned_reusable,
            "pool entry ({slot:?}, {node_id:?}) must match NodeOwner::Reusable",
        );
        if !is_owned_reusable {
            return;
        }
        self.node_owners.remove(&node_id);
        self.reusable_count = self.reusable_count.saturating_sub(1);
        if let Some(record) = self.slots.get_mut(&slot) {
            record.reusable_nodes = record.reusable_nodes.saturating_sub(1);
            record.exact_reactivation = false;
            record.remove_node(node_id);
        }
        if let Some(host) = self.prune_slot_if_unused(slot) {
            disposed.slot_hosts.push(host);
        }
        disposed.nodes.push(node_id);
    }

    /// Returns a snapshot of currently reusable nodes.
    pub fn reusable(&self) -> Vec<NodeId> {
        self.pool.nodes().collect()
    }

    /// Returns the number of slots currently active (in use during this pass).
    ///
    /// This reflects the slots that were activated via `register_active()` during
    /// the current measurement pass.
    pub fn active_slots_count(&self) -> usize {
        self.active.as_slice().len()
    }

    /// Returns the number of reusable slots in the pool.
    ///
    /// These are slots that were previously active but are now available for reuse
    /// by compatible content types.
    pub fn reusable_slots_count(&self) -> usize {
        self.reusable_count
    }

    /// Invalidates all tracked subcomposition scopes.
    ///
    /// Hosts should call this when parent-captured inputs change without directly invalidating
    /// the child scopes themselves. The next subcompose pass will then re-run active slot
    /// content instead of skipping with stale captures.
    /// Invalidating scopes alone is not a reliable "recompose on next
    /// measure" signal: the recomposer drains invalid scopes before measure
    /// runs, re-executing the RETAINED slot callbacks — parent-captured
    /// values baked into a replaced closure never flow in, yet the scopes
    /// come back valid. The generation bump is the unlaunderable half: only
    /// a measure-time compose of the slot brings it current, so clean-slot
    /// reuse stays blocked until the new content actually landed.
    pub fn invalidate_scopes(&self) {
        for scope in self
            .slots
            .values()
            .flat_map(|record| record.scopes.iter().flatten())
        {
            scope.invalidate();
        }
        self.content_generation
            .set(self.content_generation.get() + 1);
    }

    /// Records that a static composition local the slots compose under
    /// changed: every slot composed before must compose again, and run
    /// every body it holds, before it may be reused.
    pub fn invalidate_locals(&self) {
        self.bump_content_generation();
        self.locals_generation.set(self.content_generation.get());
    }

    /// Whether the slot composed before a static composition local it reads
    /// from changed; see [`Self::invalidate_locals`]. A composition another
    /// slot left counts as fresh: its scopes come back inactive, and a group
    /// entered with an inactive scope composes again anyway.
    pub fn slot_locals_stale(&self, slot_id: SlotId) -> bool {
        let changed_at = self.locals_generation.get();
        self.slots
            .get(&slot_id)
            .and_then(|record| record.composed_generation)
            .is_some_and(|(generation, _)| generation < changed_at)
    }

    /// Advances the content generation without invalidating scopes: every
    /// slot must re-compose once before clean-slot reuse may skip it again.
    /// Called when the owning node leaves its parent — a retained subtree
    /// that comes back from the reuse pool restarts its effects only if its
    /// slots actually recompose, and scope flags carry no durable trace of
    /// the detach (deactivation walks stop at nested slot-host boundaries).
    pub fn bump_content_generation(&self) {
        self.content_generation
            .set(self.content_generation.get() + 1);
    }

    /// Whether the slot last composed under the current content generation
    /// and owner-chain deactivation epoch. False after any
    /// [`Self::invalidate_scopes`], and false after any composition up the
    /// owner chain was deactivated, until a measure-time compose of this
    /// slot runs.
    pub fn slot_content_generation_current(&self, slot_id: SlotId, owner_epoch: u64) -> bool {
        self.slots
            .get(&slot_id)
            .and_then(|record| record.composed_generation)
            == Some((self.content_generation.get(), owner_epoch))
    }

    /// Records that the slot just composed under the current generation and
    /// the given owner-chain deactivation epoch.
    pub fn mark_slot_composed_current(&mut self, slot_id: SlotId, owner_epoch: u64) {
        let generation = self.content_generation.get();
        self.record(slot_id).composed_generation = Some((generation, owner_epoch));
    }

    /// Returns whether the last slot registered via [`Self::register_active`] was reused.
    ///
    /// Returns `Some(true)` if the slot already existed (was reused from pool or
    /// was recomposed), `Some(false)` if it was newly created, or `None` if no
    /// slot has been registered yet this pass.
    ///
    /// This is useful for tracking composition statistics in lazy layouts.
    pub fn was_last_slot_reused(&self) -> Option<bool> {
        self.last_slot_reused
    }

    #[doc(hidden)]
    pub fn debug_scope_ids_by_slot(&self) -> Vec<(u64, Vec<usize>)> {
        self.slots
            .iter()
            .filter_map(|(slot, record)| {
                let scopes = record.scopes.as_ref()?;
                Some((slot.raw(), scopes.iter().map(RecomposeScope::id).collect()))
            })
            .collect()
    }

    #[doc(hidden)]
    pub fn debug_slot_table_for_slot(&self, slot_id: SlotId) -> Option<Vec<crate::SlotDebugEntry>> {
        let slots = self.slots.get(&slot_id)?.composition.as_ref()?;
        Some(slots.debug_dump_slot_entries())
    }

    #[doc(hidden)]
    pub fn debug_slot_table_groups_for_slot(&self, slot_id: SlotId) -> Option<Vec<DebugSlotGroup>> {
        let slots = self.slots.get(&slot_id)?.composition.as_ref()?;
        Some(slots.debug_dump_groups())
    }

    /// Returns a snapshot of precomposed nodes.
    pub fn precomposed(&self) -> &HashMap<SlotId, Vec<NodeId>> {
        &self.precomposed_nodes
    }

    /// Removes any precomposed nodes whose slots were not activated during the
    /// current pass and returns their identifiers for disposal.
    pub fn drain_inactive_precomposed(&mut self) -> SubcomposeDisposal {
        let mut disposed = SubcomposeDisposal::default();
        self.flush_pending_slot_hosts(&mut disposed);
        if self.precomposed_count == 0 {
            return disposed;
        }
        let empty_slots: SmallVec<[SlotId; 4]> = self
            .precomposed_nodes
            .keys()
            .copied()
            .filter(|slot| !self.slot_active_in_pass(*slot))
            .collect();
        for slot in empty_slots {
            if let Some(nodes) = self.precomposed_nodes.remove(&slot) {
                for node in nodes {
                    let previous = self.node_owners.remove(&node);
                    debug_assert_eq!(
                        previous,
                        Some(NodeOwner::Precomposed(slot)),
                        "precomposed node {node:?} drained from {slot:?} had unexpected owner {previous:?}",
                    );
                    let _: Option<NodeOwner> = previous;
                    self.precomposed_count = self.precomposed_count.saturating_sub(1);
                    disposed.nodes.push(node);
                }
            }
            if let Some(host) = self.prune_slot_if_unused(slot) {
                disposed.slot_hosts.push(host);
            }
        }
        disposed
    }
}

// Whether the node pooled for `existing` may compose `requested`: the slot
// waits to be reactivated as it was, and `policy` decides the rest.
fn reusable_for(
    slots: &HashMap<SlotId, SlotRecord>,
    policy: &dyn SlotReusePolicy,
    existing: SlotId,
    requested: TypedSlot,
) -> bool {
    let record = slots.get(&existing);
    !record.is_some_and(|record| record.exact_reactivation)
        && policy.are_compatible(
            TypedSlot {
                id: existing,
                content_type: record.and_then(|record| record.content_type),
            },
            requested,
        )
}

#[cfg(test)]
#[path = "tests/subcompose_tests.rs"]
mod tests;
