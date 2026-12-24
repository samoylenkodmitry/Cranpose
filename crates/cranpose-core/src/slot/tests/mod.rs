use std::{
    any::{Any, TypeId},
    cell::Cell,
    collections::BTreeMap,
    fmt::Write as _,
    mem,
    panic::{self, AssertUnwindSafe},
    rc::Rc,
};

use super::{
    ActiveSubtreeRoot, AnchorState, ChildCursor, DetachedSubtree, GroupRange, GroupRecord,
    NodeLifecycle, NodeRecord, PayloadAnchorLifecycle, PayloadKind, PayloadRecord,
    SlotDebugEntryKind, SlotInvariantError, SlotLifecycleCoordinator, SlotPassMode,
    SlotRetentionDebugStats, SlotTable, SlotTableDebugStats, SlotTreeContext, SlotWriteSession,
    SlotWriteSessionState, ValueSlotError,
};
use crate::{
    AnchorId, Applier, Key, MemoryApplier, Node, NodeId, RecomposeScope, ScopeId,
    collections::map::HashMap,
    retention::{RetainKey, RetentionManager},
    runtime::TestRuntime,
    slot::{
        ActiveGroupId, GroupKey, GroupKeySeed, GroupStart, GroupStartKind, NodeSlotUpdate,
        PayloadAnchor, ValueSlotId,
    },
};

struct SlotHarness {
    table: SlotTable,
    lifecycle: SlotLifecycleCoordinator,
    state: SlotWriteSessionState,
    applier: MemoryApplier,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct PayloadIdentity {
    anchor: PayloadAnchor,
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct SlotIdentitySnapshot {
    active_group_anchors: Vec<AnchorId>,
    retained_group_anchors: Vec<AnchorId>,
    active_payload_anchors: Vec<PayloadIdentity>,
    retained_payload_anchors: Vec<PayloadIdentity>,
    value_slots: Vec<ValueSlotId>,
    scope_ids: Vec<ScopeId>,
    debug_stats: SlotTableDebugStats,
}

struct UnmountTrackingNode {
    unmounts: Rc<Cell<usize>>,
}

impl UnmountTrackingNode {
    fn new(unmounts: Rc<Cell<usize>>) -> Self {
        Self { unmounts }
    }
}

impl Node for UnmountTrackingNode {
    fn unmount(&mut self) {
        self.unmounts.set(self.unmounts.get() + 1);
    }
}

impl SlotHarness {
    fn new() -> Self {
        Self {
            table: SlotTable::new(),
            lifecycle: SlotLifecycleCoordinator::default(),
            state: SlotWriteSessionState::default(),
            applier: MemoryApplier::new(),
        }
    }

    fn begin_pass(&mut self, mode: SlotPassMode) {
        self.state.reset_for_pass(mode);
    }

    fn session<R>(&mut self, f: impl FnOnce(&mut SlotWriteSession<'_>) -> R) -> R {
        let mut session = self
            .table
            .write_session(&mut self.lifecycle, &mut self.state);
        let result = f(&mut session);
        self.state.flush_payload_location_refreshes(&mut self.table);
        self.state
            .validate(&self.table)
            .expect("slot writer state must stay within active table bounds");
        result
    }

    fn finish_pass(&mut self) {
        let finalized = {
            let mut session = self
                .table
                .write_session(&mut self.lifecycle, &mut self.state);
            session.finalize_pass()
        };
        if let Some(leftovers) = finalized.leftovers {
            for subtree in leftovers.dispose_subtrees {
                let mut remaining = None;
                crate::slot::dispose_fresh_subtree_roots(
                    &subtree,
                    &mut self.applier,
                    &mut remaining,
                )
                .expect("test slot pass finalization should dispose open-frame subtrees");
                self.table.invalidate_detached_subtree_anchors(&subtree);
                self.lifecycle.queue_subtree_disposal(subtree);
            }
            for mut node in leftovers.direct_nodes {
                crate::slot::dispose_pending_node_now(&mut self.applier, &mut node)
                    .expect("test slot pass finalization should dispose open-frame direct nodes");
            }
        }
        for subtree in finalized.root_detached {
            self.table.invalidate_detached_subtree_anchors(&subtree);
            self.lifecycle.queue_subtree_disposal(subtree);
        }
        self.lifecycle.flush_pending_drops();
        self.table.debug_verify();
    }

    fn identity_snapshot(
        &self,
        retention: Option<&RetentionManager>,
        value_slots: &[ValueSlotId],
    ) -> SlotIdentitySnapshot {
        let mut scope_ids = scope_labels(self.table.scopes());
        let mut retained_group_anchors = Vec::new();
        let mut retained_payload_anchors = Vec::new();
        let retention_stats = if let Some(retention) = retention {
            for subtree in retention.subtrees() {
                retained_group_anchors.extend(subtree.groups.iter().map(|group| group.anchor));
                retained_payload_anchors.extend(subtree.payloads.iter().map(PayloadIdentity::from));
                scope_ids.extend(scope_labels(subtree.scopes()));
            }
            retention.debug_stats()
        } else {
            Default::default()
        };

        SlotIdentitySnapshot {
            active_group_anchors: self.table.groups.iter().map(|group| group.anchor).collect(),
            retained_group_anchors,
            active_payload_anchors: self
                .table
                .payloads
                .iter()
                .map(PayloadIdentity::from)
                .collect(),
            retained_payload_anchors,
            value_slots: value_slots.to_vec(),
            scope_ids,
            debug_stats: SlotTableDebugStats::from_parts(
                self.table.debug_stats(),
                self.lifecycle.debug_stats(),
                slot_retention_stats(retention_stats),
            ),
        }
    }
}

impl From<&PayloadRecord> for PayloadIdentity {
    fn from(record: &PayloadRecord) -> Self {
        Self {
            anchor: record.anchor(),
        }
    }
}

impl From<ValueSlotId> for PayloadIdentity {
    fn from(slot: ValueSlotId) -> Self {
        Self {
            anchor: slot.anchor(),
        }
    }
}

thread_local! {
    static SCOPE_RUNTIME: TestRuntime = TestRuntime::new();
    static LABELED_SCOPES: std::cell::RefCell<HashMap<ScopeId, RecomposeScope>> =
        std::cell::RefCell::new(HashMap::default());
}

fn labeled_scope(label: ScopeId) -> RecomposeScope {
    LABELED_SCOPES.with(|scopes| {
        scopes
            .borrow_mut()
            .entry(label)
            .or_insert_with(|| {
                SCOPE_RUNTIME.with(|runtime| RecomposeScope::new_for_test(runtime.handle()))
            })
            .clone()
    })
}

fn scope_label(scope: Option<&RecomposeScope>) -> Option<ScopeId> {
    let scope = scope?;
    LABELED_SCOPES.with(|scopes| {
        scopes
            .borrow()
            .iter()
            .find(|(_, labeled)| *labeled == scope)
            .map(|(label, _)| *label)
    })
}

fn scope_labels<'a>(scopes: impl Iterator<Item = &'a RecomposeScope>) -> Vec<ScopeId> {
    scopes
        .filter_map(|scope| scope_label(Some(scope)))
        .collect()
}

fn active_scope_anchor(table: &SlotTable, label: ScopeId) -> Option<AnchorId> {
    let group = table.active_group_for_scope(&labeled_scope(label))?;
    table.try_active_group_anchor(group)
}

fn slot_retention_stats(stats: crate::retention::RetentionDebugStats) -> SlotRetentionDebugStats {
    SlotRetentionDebugStats {
        retained_subtree_count: stats.subtree_count,
        retained_group_count: stats.group_count,
        retained_payload_count: stats.payload_count,
        retained_node_count: stats.node_count,
        retained_scope_count: stats.scope_count,
        retained_anchor_count: stats.anchor_count,
        retained_heap_bytes: stats.heap_bytes,
        retained_evictions_total: stats.evictions_total,
    }
}

fn begin_unkeyed(
    session: &mut SlotWriteSession<'_>,
    key: Key,
    restored: Option<DetachedSubtree>,
) -> GroupStart<ActiveGroupId> {
    let group_key = session.reserve_group_key(GroupKeySeed::unkeyed(key));
    session.begin_group(group_key, restored.map(Box::new), None)
}

fn begin_keyed(
    session: &mut SlotWriteSession<'_>,
    static_key: Key,
    explicit_key: Key,
    restored: Option<DetachedSubtree>,
) -> GroupStart<ActiveGroupId> {
    let group_key = session.reserve_group_key(GroupKeySeed::keyed(static_key, explicit_key));
    session.begin_group(group_key, restored.map(Box::new), None)
}

fn composed_parent_child_table(
    parent_key: Key,
    child_key: Key,
    child_scope: Option<RecomposeScope>,
) -> SlotTable {
    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, parent_key, None);

        let child = begin_unkeyed(session, child_key, None);
        if let Some(scope_id) = child_scope {
            session.set_group_scope(child.group, scope_id);
        }
        let child_result = session.finish_group_body();
        assert!(child_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();
    harness.table
}

fn detached_single_child_with_options(
    parent_key: Key,
    child_key: Key,
    child_scope: Option<ScopeId>,
    record_child_payload: bool,
    record_child_node: bool,
) -> (SlotHarness, DetachedSubtree, Option<NodeId>) {
    let mut harness = SlotHarness::new();
    let child_node = record_child_node.then(|| {
        harness
            .applier
            .create(Box::new(UnmountTrackingNode::new(Rc::new(Cell::new(0)))))
    });
    let child_generation = child_node.map(|id| harness.applier.node_generation(id));

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, parent_key, None);

        let child = begin_unkeyed(session, child_key, None);
        if let Some(scope_id) = child_scope {
            session.set_group_scope(child.group, labeled_scope(scope_id));
        }
        if record_child_payload {
            let _ = session.value_slot_with_kind(
                PayloadKind::Internal,
                crate::slot::BRANCH_PATH_ROOT,
                || 17_i32,
            );
        }
        if let (Some(node_id), Some(generation)) = (child_node, child_generation) {
            session.record_node_with_parent(
                node_id,
                generation,
                None,
                crate::slot::BRANCH_PATH_ROOT,
            );
        }
        let child_result = session.finish_group_body();
        assert!(child_result.detached_children.is_empty());
        session.end_group();
        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    let detached = harness.session(|session| {
        begin_unkeyed(session, parent_key, None);
        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();
    (harness, detached, child_node)
}

fn detached_single_child(parent_key: Key, child_key: Key) -> (SlotHarness, DetachedSubtree) {
    let (harness, detached, _) =
        detached_single_child_with_options(parent_key, child_key, None, false, false);
    (harness, detached)
}

fn restore_detached_child(
    table: &mut SlotTable,
    parent_anchor: AnchorId,
    insert_index: usize,
    key: GroupKey,
    detached: DetachedSubtree,
) -> AnchorId {
    match try_restore_detached_child(table, parent_anchor, insert_index, key, detached) {
        Ok(anchor) => anchor,
        Err(_) => panic!("test detached subtree restore should succeed"),
    }
}

fn try_restore_detached_child(
    table: &mut SlotTable,
    parent_anchor: AnchorId,
    insert_index: usize,
    key: GroupKey,
    detached: DetachedSubtree,
) -> Result<AnchorId, DetachedSubtree> {
    table.restore_subtree(
        ChildCursor::new(parent_anchor, insert_index),
        key,
        detached,
        None,
    )
}

fn detached_child_with_grandchild(
    parent_key: Key,
    child_key: Key,
    grandchild_key: Key,
) -> (SlotHarness, DetachedSubtree) {
    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, parent_key, None);
        begin_unkeyed(session, child_key, None);
        begin_unkeyed(session, grandchild_key, None);
        let grandchild_result = session.finish_group_body();
        assert!(grandchild_result.detached_children.is_empty());
        session.end_group();
        let child_result = session.finish_group_body();
        assert!(child_result.detached_children.is_empty());
        session.end_group();
        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    let detached = harness.session(|session| {
        begin_unkeyed(session, parent_key, None);
        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();
    (harness, detached)
}

fn composed_group_with_value_and_node_table(group_key: Key) -> SlotTable {
    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, group_key, None);
        let _ = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 17_i32,
        );
        session.record_node_with_parent(NodeId(31), 1, None, crate::slot::BRANCH_PATH_ROOT);
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();
    harness.table
}

fn detached_group_payloads(subtree: &DetachedSubtree, group_index: usize) -> &[PayloadRecord] {
    let group = &subtree.groups[group_index];
    let start = group.payload_start as usize;
    let end = start + group.payload_len as usize;
    &subtree.payloads[start..end]
}

fn detached_group_nodes(subtree: &DetachedSubtree, group_index: usize) -> &[NodeRecord] {
    let group = &subtree.groups[group_index];
    let start = group.node_start as usize;
    let end = start + subtree.group_side.node_len(group) as usize;
    &subtree.nodes[start..end]
}

fn node_ids_in_current_subtree(session: &SlotWriteSession<'_>) -> Vec<NodeId> {
    let frame = session
        .state
        .group_stack
        .last()
        .expect("node inspection requires an active group");
    let group_index = session.table.current_group_index(frame.group_anchor);
    let subtree_end = session.table.group_subtree_end_at_index(group_index);
    let mut nodes =
        Vec::with_capacity(session.table.group_subtree_node_count_at_index(group_index));
    for index in group_index..subtree_end {
        nodes.extend(
            session
                .table
                .group_node_records_at(index)
                .iter()
                .map(|node| node.id()),
        );
    }
    nodes
}

fn anchor_is_active(table: &SlotTable, anchor: AnchorId) -> bool {
    table.anchors.active_index(anchor).is_some()
}

fn exercise_slot_write_session_surface(
    slots: &mut SlotWriteSession<'_>,
    group_key: GroupKey,
    scope_id: ScopeId,
) -> (ActiveGroupId, ValueSlotId) {
    let started = slots.begin_group(group_key, None, None);
    assert_eq!(started.kind, GroupStartKind::Inserted);
    slots.set_group_scope(started.group, labeled_scope(scope_id));

    let slot =
        slots.value_slot_with_kind(PayloadKind::Internal, crate::slot::BRANCH_PATH_ROOT, || {
            7_i32
        });

    let recorded =
        slots.record_node_with_parent(NodeId(55), 1, None, crate::slot::BRANCH_PATH_ROOT);
    assert_eq!(
        recorded,
        NodeSlotUpdate::Inserted {
            id: NodeId(55),
            generation: 1,
        },
    );
    assert_eq!(node_ids_in_current_subtree(slots), vec![NodeId(55)]);

    let result = slots.finish_group_body();
    assert!(result.detached_children.is_empty());
    slots.end_group();
    (started.group, slot)
}

fn next_bool(seed: &mut u64) -> bool {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed & 1) == 0
}

fn shuffle<T>(values: &mut [T], seed: &mut u64) {
    for index in (1..values.len()).rev() {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        let swap_with = (*seed as usize) % (index + 1);
        values.swap(index, swap_with);
    }
}

mod basic;
mod cursor_invariants;
mod detach_restore;
mod keyed_reorder;
mod model;
mod nested_model;
mod nodes;
mod payloads;
mod performance;
mod retention;
mod validation;
mod writer_state;
