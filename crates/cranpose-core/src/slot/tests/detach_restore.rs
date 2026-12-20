use super::*;
use crate::NodeError;

struct RemoveFailingApplier;

impl Applier for RemoveFailingApplier {
    fn create(&mut self, _node: Box<dyn Node>) -> NodeId {
        unreachable!("disposal propagation test does not create nodes")
    }

    fn get_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        Err(NodeError::Missing { id })
    }

    fn get_ref(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        Err(NodeError::Missing { id })
    }

    fn remove(&mut self, id: NodeId) -> Result<(), NodeError> {
        Err(NodeError::MissingContext {
            id,
            reason: "forced remove failure",
        })
    }

    fn node_generation(&self, _id: NodeId) -> u32 {
        0
    }
}

#[test]
fn immediate_detached_subtree_disposal_propagates_remove_failure() {
    const NODE_ID: NodeId = NodeId(77);
    let owner = AnchorId::new(1);
    let subtree = DetachedSubtree {
        groups: vec![crate::slot::DetachedGroup::new(
            GroupRecord {
                static_key: Key(900),
                ordinal: 0,
                parent_anchor: AnchorId::INVALID,
                depth_and_flags: GroupRecord::pack_depth(0),
                subtree_len: 1,
                payload_start: 0,
                payload_len: 0,
                node_start: 0,
                node_len_inline: 1,
                subtree_node_count: 1,
                generation: 0,
                anchor: owner,
                scope: None,
            },
            None,
        )],
        group_side: crate::slot::GroupSideData::default(),
        source_origin: crate::slot::types::DetachedNodeSources::None,
        payloads: Vec::new(),
        nodes: vec![NodeRecord::with_lifecycle(
            NODE_ID,
            None,
            0,
            NodeLifecycle::RetainedDetached,
            0,
        )],
    };
    let mut applier = RemoveFailingApplier;

    assert_eq!(
        crate::slot::detach::dispose_detached_subtree_now(&mut applier, &subtree),
        Err(NodeError::MissingContext {
            id: NODE_ID,
            reason: "forced remove failure",
        })
    );
}

#[test]
fn detached_subtree_root_node_metadata_falls_back_to_all_nodes() {
    const NODE_ID: NodeId = NodeId(88);
    let owner = AnchorId::new(1);
    let subtree = DetachedSubtree {
        groups: vec![crate::slot::DetachedGroup::new(
            GroupRecord {
                static_key: Key(901),
                ordinal: 0,
                parent_anchor: AnchorId::INVALID,
                depth_and_flags: GroupRecord::pack_depth(0),
                subtree_len: 1,
                payload_start: 0,
                payload_len: 0,
                node_start: 0,
                node_len_inline: 1,
                subtree_node_count: 1,
                generation: 0,
                anchor: owner,
                scope: None,
            },
            None,
        )],
        group_side: crate::slot::GroupSideData::default(),
        source_origin: crate::slot::types::DetachedNodeSources::None,
        payloads: Vec::new(),
        nodes: vec![NodeRecord::with_lifecycle(
            NODE_ID,
            Some(NODE_ID),
            0,
            NodeLifecycle::RetainedDetached,
            0,
        )],
    };
    let root_nodes = subtree.collect_checked_root_nodes("test");

    assert_eq!(root_nodes.as_slice(), &[NODE_ID]);
}

#[test]
fn detach_restore_preserves_nested_payloads_and_scopes() {
    const PARENT_KEY: u64 = 100;
    const CHILD_KEY: u64 = 200;
    const GRANDCHILD_KEY: u64 = 300;
    const CHILD_SCOPE: ScopeId = 7;
    const GRANDCHILD_SCOPE: ScopeId = 8;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (child_slot, grandchild_slot, child_anchor) = harness.session(|session| {
        begin_unkeyed(session, Key(PARENT_KEY), None);

        let child = begin_unkeyed(session, Key(CHILD_KEY), None);
        session.set_group_scope(child.group, labeled_scope(CHILD_SCOPE));
        let child_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 70_i32,
        );
        session.record_node_with_parent(NodeId(21), 1, None, crate::slot::BRANCH_PATH_ROOT);

        let grandchild = begin_unkeyed(session, Key(GRANDCHILD_KEY), None);
        session.set_group_scope(grandchild.group, labeled_scope(GRANDCHILD_SCOPE));
        let grandchild_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 110_i32,
        );
        session.record_node_with_parent(NodeId(22), 1, None, crate::slot::BRANCH_PATH_ROOT);
        let grandchild_result = session.finish_group_body();
        assert!(grandchild_result.detached_children.is_empty());
        session.end_group();

        let child_result = session.finish_group_body();
        assert!(child_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();

        (child_slot, grandchild_slot, child.anchor)
    });
    harness.finish_pass();
    harness.table.write_value(child_slot, 71_i32);
    harness.table.write_value(grandchild_slot, 111_i32);

    harness.begin_pass(SlotPassMode::Compose);
    let detached = harness.session(|session| {
        begin_unkeyed(session, Key(PARENT_KEY), None);
        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();
    assert!(
        !anchor_is_active(&harness.table, child_anchor),
        "detached child must leave the active anchor index"
    );
    assert_eq!(
        harness.table.anchors.state(child_anchor),
        Some(AnchorState::Detached),
        "detached child must remain addressable as detached until restored or disposed"
    );
    let detached_child_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(child_slot);
    }));
    assert!(
        detached_child_read.is_err(),
        "detached child payload anchors must stop resolving while inactive"
    );
    let detached_grandchild_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(grandchild_slot);
    }));
    assert!(
        detached_grandchild_read.is_err(),
        "detached nested payload anchors must stop resolving while inactive"
    );
    assert_eq!(detached.groups[0].parent_anchor, AnchorId::INVALID);
    assert_eq!(detached.groups[0].depth(), 0);
    assert_eq!(detached.groups[1].parent_anchor, detached.groups[0].anchor);
    assert_eq!(detached.groups[1].depth(), 1);

    harness.begin_pass(SlotPassMode::Compose);
    let (
        child_kind,
        restored_child_scope,
        restored_child_slot,
        grandchild_kind,
        restored_grandchild_scope,
        restored_grandchild_slot,
    ) = harness.session(move |session| {
        begin_unkeyed(session, Key(PARENT_KEY), None);

        let child = begin_unkeyed(session, Key(CHILD_KEY), Some(detached));
        let child_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 0_i32,
        );

        let grandchild = begin_unkeyed(session, Key(GRANDCHILD_KEY), None);
        let grandchild_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 0_i32,
        );
        let grandchild_result = session.finish_group_body();
        assert!(grandchild_result.detached_children.is_empty());
        session.end_group();

        let child_result = session.finish_group_body();
        assert!(child_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();

        (
            child.kind,
            scope_label(child.scope.as_ref()),
            child_slot,
            grandchild.kind,
            scope_label(grandchild.scope.as_ref()),
            grandchild_slot,
        )
    });
    harness.finish_pass();

    assert_eq!(child_kind, GroupStartKind::Restored);
    assert_eq!(restored_child_scope, Some(CHILD_SCOPE));
    assert_eq!(grandchild_kind, GroupStartKind::Reused);
    assert_eq!(restored_grandchild_scope, Some(GRANDCHILD_SCOPE));
    assert_eq!(restored_child_slot, child_slot);
    assert_eq!(restored_grandchild_slot, grandchild_slot);
    assert_eq!(*harness.table.read_value::<i32>(child_slot), 71);
    assert_eq!(*harness.table.read_value::<i32>(grandchild_slot), 111);
    assert_eq!(*harness.table.read_value::<i32>(restored_child_slot), 71);
    assert_eq!(
        *harness.table.read_value::<i32>(restored_grandchild_slot),
        111
    );
}

#[test]
fn restore_subtree_between_existing_siblings_reactivates_scope_and_anchor_indexes() {
    const PARENT_KEY: u64 = 320;
    const CHILD_A_KEY: u64 = 321;
    const CHILD_B_KEY: u64 = 322;
    const CHILD_C_KEY: u64 = 323;
    const CHILD_B_SCOPE: ScopeId = 324;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (parent_anchor, child_a_anchor, child_b_anchor, child_c_anchor, child_b_slot) = harness
        .session(|session| {
            let parent = begin_unkeyed(session, Key(PARENT_KEY), None);

            let child_a = begin_unkeyed(session, Key(CHILD_A_KEY), None);
            let child_a_result = session.finish_group_body();
            assert!(child_a_result.detached_children.is_empty());
            session.end_group();

            let child_b = begin_unkeyed(session, Key(CHILD_B_KEY), None);
            session.set_group_scope(child_b.group, labeled_scope(CHILD_B_SCOPE));
            let child_b_slot = session.value_slot_with_kind(
                PayloadKind::Internal,
                crate::slot::BRANCH_PATH_ROOT,
                || 80_i32,
            );
            let child_b_result = session.finish_group_body();
            assert!(child_b_result.detached_children.is_empty());
            session.end_group();

            let child_c = begin_unkeyed(session, Key(CHILD_C_KEY), None);
            let child_c_result = session.finish_group_body();
            assert!(child_c_result.detached_children.is_empty());
            session.end_group();

            let parent_result = session.finish_group_body();
            assert!(parent_result.detached_children.is_empty());
            session.end_group();

            (
                parent.anchor,
                child_a.anchor,
                child_b.anchor,
                child_c.anchor,
                child_b_slot,
            )
        });
    harness.finish_pass();
    harness.table.write_value(child_b_slot, 88_i32);

    harness.begin_pass(SlotPassMode::Compose);
    let detached = harness.session(|session| {
        begin_unkeyed(session, Key(PARENT_KEY), None);

        begin_unkeyed(session, Key(CHILD_A_KEY), None);
        let child_a_result = session.finish_group_body();
        assert!(child_a_result.detached_children.is_empty());
        session.end_group();

        begin_unkeyed(session, Key(CHILD_C_KEY), None);
        let child_c_result = session.finish_group_body();
        assert!(child_c_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();

    assert_eq!(
        harness.table.anchors.state(child_b_anchor),
        Some(AnchorState::Detached)
    );
    assert!(
        harness
            .table
            .active_group_for_scope(&labeled_scope(CHILD_B_SCOPE))
            .is_none(),
        "detached scopes must leave the active scope index"
    );

    let insert_index = harness.table.current_group_index(child_c_anchor);
    let restored_anchor = restore_detached_child(
        &mut harness.table,
        parent_anchor,
        insert_index,
        detached.root_key(),
        detached,
    );

    assert_eq!(restored_anchor, child_b_anchor);
    assert_eq!(
        harness.table.anchors.state(restored_anchor),
        Some(AnchorState::Active(2))
    );
    assert_eq!(harness.table.groups[1].anchor, child_a_anchor);
    assert_eq!(harness.table.groups[2].anchor, child_b_anchor);
    assert_eq!(harness.table.groups[3].anchor, child_c_anchor);

    let restored_group = harness
        .table
        .active_group_for_scope(&labeled_scope(CHILD_B_SCOPE))
        .expect("restored child scope must become active again");
    assert_eq!(
        harness.table.active_group_anchor(restored_group),
        child_b_anchor
    );
    assert_eq!(*harness.table.read_value::<i32>(child_b_slot), 88);
    assert_eq!(harness.table.validate(), Ok(()));
}

#[test]
fn middle_subtree_detach_and_retained_restore_preserve_payloads_nodes_and_scopes() {
    const PARENT_KEY: u64 = 340;
    const CHILD_A_KEY: u64 = 341;
    const CHILD_B_KEY: u64 = 342;
    const CHILD_C_KEY: u64 = 343;
    const CHILD_B_SCOPE: ScopeId = 344;
    const CHILD_B_NODE: NodeId = NodeId(345);

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (parent_anchor, child_b_anchor, child_b_slot) = harness.session(|session| {
        let parent = begin_unkeyed(session, Key(PARENT_KEY), None);

        begin_unkeyed(session, Key(CHILD_A_KEY), None);
        let child_a_result = session.finish_group_body();
        assert!(child_a_result.detached_children.is_empty());
        session.end_group();

        let child_b = begin_unkeyed(session, Key(CHILD_B_KEY), None);
        session.set_group_scope(child_b.group, labeled_scope(CHILD_B_SCOPE));
        let child_b_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 64_i32,
        );
        session.record_node_with_parent(CHILD_B_NODE, 1, None, crate::slot::BRANCH_PATH_ROOT);
        let child_b_result = session.finish_group_body();
        assert!(child_b_result.detached_children.is_empty());
        session.end_group();

        begin_unkeyed(session, Key(CHILD_C_KEY), None);
        let child_c_result = session.finish_group_body();
        assert!(child_c_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();

        (parent.anchor, child_b.anchor, child_b_slot)
    });
    harness.finish_pass();
    harness.table.write_value(child_b_slot, 128_i32);

    harness.begin_pass(SlotPassMode::Compose);
    let detached = harness.session(|session| {
        let parent = begin_unkeyed(session, Key(PARENT_KEY), None);
        assert_eq!(parent.anchor, parent_anchor);

        begin_unkeyed(session, Key(CHILD_A_KEY), None);
        let child_a_result = session.finish_group_body();
        assert!(child_a_result.detached_children.is_empty());
        session.end_group();

        begin_unkeyed(session, Key(CHILD_C_KEY), None);
        let child_c_result = session.finish_group_body();
        assert!(child_c_result.detached_children.is_empty());
        session.end_group();

        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();

    assert_eq!(detached.root_key().static_key, Key(CHILD_B_KEY));
    assert_eq!(
        detached.group_anchors().collect::<Vec<_>>(),
        vec![child_b_anchor]
    );
    assert_eq!(detached.payload_count(), 1);
    assert_eq!(
        detached.node_ids_iter().collect::<Vec<_>>(),
        vec![CHILD_B_NODE]
    );
    assert_eq!(scope_labels(detached.scopes()), vec![CHILD_B_SCOPE]);
    assert_eq!(harness.table.groups[1].static_key, Key(CHILD_A_KEY));
    assert_eq!(harness.table.groups[2].static_key, Key(CHILD_C_KEY));

    let retain_key = RetainKey {
        parent_scope: None,
        key: detached.root_key(),
    };
    let mut retention = RetentionManager::default();
    retention.insert(retain_key, detached);
    let restored = retention
        .take(retain_key)
        .expect("retained middle subtree must restore");

    harness.begin_pass(SlotPassMode::Compose);
    let (restored_kind, restored_scope, restored_slot, restored_node) =
        harness.session(|session| {
            let parent = begin_unkeyed(session, Key(PARENT_KEY), None);
            assert_eq!(parent.anchor, parent_anchor);

            begin_unkeyed(session, Key(CHILD_A_KEY), None);
            let child_a_result = session.finish_group_body();
            assert!(child_a_result.detached_children.is_empty());
            session.end_group();

            let child_b = begin_unkeyed(session, Key(CHILD_B_KEY), Some(restored));
            let restored_slot = session.value_slot_with_kind(
                PayloadKind::Internal,
                crate::slot::BRANCH_PATH_ROOT,
                || 0_i32,
            );
            let restored_node = session.current_node_record();
            let recorded = session.record_node_with_parent(
                CHILD_B_NODE,
                1,
                None,
                crate::slot::BRANCH_PATH_ROOT,
            );
            assert_eq!(
                recorded,
                NodeSlotUpdate::Reused {
                    id: CHILD_B_NODE,
                    generation: 1,
                },
            );
            let child_b_result = session.finish_group_body();
            assert!(child_b_result.detached_children.is_empty());
            session.end_group();

            begin_unkeyed(session, Key(CHILD_C_KEY), None);
            let child_c_result = session.finish_group_body();
            assert!(child_c_result.detached_children.is_empty());
            session.end_group();

            let parent_result = session.finish_group_body();
            assert!(parent_result.detached_children.is_empty());
            session.end_group();

            (
                child_b.kind,
                scope_label(child_b.scope.as_ref()),
                restored_slot,
                restored_node,
            )
        });
    harness.finish_pass();

    assert_eq!(restored_kind, GroupStartKind::Restored);
    assert_eq!(restored_scope, Some(CHILD_B_SCOPE));
    assert_eq!(restored_slot, child_b_slot);
    assert_eq!(
        restored_node,
        Some((CHILD_B_NODE, 1, crate::slot::BRANCH_PATH_ROOT))
    );
    assert_eq!(*harness.table.read_value::<i32>(child_b_slot), 128);
    assert_eq!(
        active_scope_anchor(&harness.table, CHILD_B_SCOPE),
        Some(child_b_anchor)
    );
    assert_eq!(harness.table.validate(), Ok(()));
}

#[test]
fn restore_subtree_rejects_mismatched_root_key_without_mutating_table() {
    const PARENT_KEY: u64 = 354;
    const CHILD_KEY: u64 = 355;

    let (mut harness, detached) = detached_single_child(Key(PARENT_KEY), Key(CHILD_KEY));
    let parent_anchor = harness.table.groups[0].anchor;
    let group_count_before = harness.table.groups.len();
    let detached_anchor = detached
        .group_anchors()
        .next()
        .expect("detached subtree must contain an anchor");
    let wrong_key = GroupKey::new(Key(CHILD_KEY + 1), None, 0);

    let restore =
        try_restore_detached_child(&mut harness.table, parent_anchor, 1, wrong_key, detached);
    assert!(
        restore.is_err(),
        "restoring a detached subtree under a different group key must be rejected",
    );
    assert_eq!(harness.table.groups.len(), group_count_before);
    assert_eq!(
        harness.table.anchor_state(detached_anchor),
        Some(AnchorState::Detached),
        "failed restore must leave the detached anchor out of the active table",
    );
    harness.table.debug_verify();
}

#[test]
fn restore_subtree_rejects_empty_detached_subtree_without_mutating_table() {
    const PARENT_KEY: u64 = 356;
    const CHILD_KEY: u64 = 357;

    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    let parent_anchor = harness.session(|session| {
        let parent = begin_unkeyed(session, Key(PARENT_KEY), None);
        let parent_result = session.finish_group_body();
        assert!(parent_result.detached_children.is_empty());
        session.end_group();
        parent.anchor
    });
    harness.finish_pass();

    let group_count_before = harness.table.groups.len();
    let empty_subtree = DetachedSubtree {
        groups: Vec::new(),
        group_side: crate::slot::GroupSideData::default(),
        source_origin: crate::slot::types::DetachedNodeSources::None,
        payloads: Vec::new(),
        nodes: Vec::new(),
    };
    let restore_key = GroupKey::new(Key(CHILD_KEY), None, 0);
    let restore = try_restore_detached_child(
        &mut harness.table,
        parent_anchor,
        1,
        restore_key,
        empty_subtree,
    );

    assert!(
        restore.is_err(),
        "restoring an empty detached subtree must be rejected without panicking",
    );
    assert_eq!(harness.table.groups.len(), group_count_before);
    harness.table.debug_verify();
}

#[test]
fn empty_detached_subtree_root_scope_id_is_absent() {
    let empty_subtree = DetachedSubtree {
        groups: Vec::new(),
        group_side: crate::slot::GroupSideData::default(),
        source_origin: crate::slot::types::DetachedNodeSources::None,
        payloads: Vec::new(),
        nodes: Vec::new(),
    };

    assert_eq!(
        empty_subtree
            .root_scope()
            .and_then(|scope| scope_label(Some(scope))),
        None
    );
}

#[test]
fn removing_conditional_child_returns_detached_subtree() {
    const PARENT_KEY: u64 = 350;
    const CHILD_KEY: u64 = 351;
    const CHILD_SCOPE: ScopeId = 91;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, Key(PARENT_KEY), None);

        let child = begin_unkeyed(session, Key(CHILD_KEY), None);
        session.set_group_scope(child.group, labeled_scope(CHILD_SCOPE));
        let _ = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 17_i32,
        );
        session.record_node_with_parent(NodeId(41), 1, None, crate::slot::BRANCH_PATH_ROOT);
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
        begin_unkeyed(session, Key(PARENT_KEY), None);
        let parent_result = session.finish_group_body();
        session.end_group();
        assert_eq!(parent_result.detached_children.len(), 1);
        parent_result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();

    assert_eq!(detached.root_key().static_key, Key(CHILD_KEY));
    assert_eq!(
        detached
            .root_scope()
            .and_then(|scope| scope_label(Some(scope))),
        Some(CHILD_SCOPE)
    );
    assert_eq!(detached.group_count(), 1);
    assert_eq!(detached.node_count(), 1);
    assert_eq!(
        detached.node_ids_iter().collect::<Vec<_>>(),
        vec![NodeId(41)]
    );
    let mut root_nodes = Vec::new();
    detached.collect_root_nodes_into(&mut root_nodes);
    assert_eq!(root_nodes, vec![NodeId(41)]);
    assert_eq!(
        detached.node_states().collect::<Vec<_>>(),
        vec![(NodeId(41), NodeLifecycle::Active)]
    );
    assert_eq!(scope_labels(detached.scopes()), vec![CHILD_SCOPE]);
    assert_eq!(detached.group_anchors().count(), 1);
    assert_eq!(detached.groups[0].parent_anchor, AnchorId::INVALID);
    assert_eq!(detached.groups[0].depth(), 0);
}

#[test]
fn group_side_data_preserves_explicit_keys_and_large_node_lens_across_detach_and_adopt() {
    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    let child_anchor = harness.session(|session| {
        begin_unkeyed(session, Key(77_000), None);
        let child = begin_keyed(session, Key(77_001), Key(99_001), None);
        session.end_group();
        session.end_group();
        child.anchor
    });
    harness.finish_pass();

    let child_idx = harness.table.active_group_index(child_anchor).unwrap();
    harness.table.group_side.set_node_len(
        &mut harness.table.groups[child_idx],
        u32::from(u16::MAX) + 5,
    );
    assert_eq!(
        harness.table.group_node_len_at(child_idx),
        usize::from(u16::MAX) + 5
    );
    harness
        .table
        .group_side
        .set_node_len(&mut harness.table.groups[child_idx], 42);
    assert_eq!(harness.table.group_node_len_at(child_idx), 42);
    harness
        .table
        .group_side
        .set_node_len(&mut harness.table.groups[child_idx], 0);
    assert_eq!(harness.table.group_node_len_at(child_idx), 0);

    harness.begin_pass(SlotPassMode::Compose);
    let mut detached = harness.session(|session| {
        begin_unkeyed(session, Key(77_000), None);
        let result = session.finish_group_body();
        session.end_group();
        assert_eq!(result.detached_children.len(), 1);
        result.detached_children.into_iter().next().unwrap()
    });
    harness.finish_pass();
    assert_eq!(detached.root_key().explicit_key(), Some(Key(99_001)));

    let mut target = SlotTable::new();
    assert!(target.adopt_detached_subtree(&mut detached));
    assert_eq!(detached.root_key().explicit_key(), Some(Key(99_001)));
    let adopted_anchor = detached.groups[0].anchor;
    let restored = target
        .restore_subtree(
            ChildCursor::new(AnchorId::INVALID, 0),
            detached.root_key(),
            detached,
            None,
        )
        .ok()
        .expect("adopted keyed subtree restores cleanly");
    assert_eq!(restored, adopted_anchor);
    let restored_idx = target.active_group_index(restored).unwrap();
    assert_eq!(
        target
            .explicit_keys
            .explicit_key(&target.groups[restored_idx]),
        Some(Key(99_001))
    );
    assert_eq!(target.validate(), Ok(()));
}

struct DropTracker(Rc<Cell<usize>>);

impl Drop for DropTracker {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

struct FailedFinishFixture {
    host: crate::SlotsHost,
    folds: Rc<crate::slot::BranchFolds>,
    applier: MemoryApplier,
    detached: Vec<DetachedSubtree>,
    drops_1: Rc<Cell<usize>>,
    drops_2: Rc<Cell<usize>>,
    reject_node_1: NodeId,
    reject_node_2: NodeId,
    live_node: NodeId,
    live_gen: u32,
}

fn setup_failed_finish_fixture() -> FailedFinishFixture {
    let mut applier = MemoryApplier::new();
    let host = crate::SlotsHost::new(SlotTable::default());
    let folds = Rc::new(crate::slot::BranchFolds::default());
    let drops_1 = Rc::new(Cell::new(0usize));
    let drops_2 = Rc::new(Cell::new(0usize));

    let reject_node_1 = applier.create(Box::new(UnmountTrackingNode::new(Rc::new(Cell::new(0)))));
    let reject_gen_1 = applier.node_generation(reject_node_1);
    let reject_node_2 = applier.create(Box::new(UnmountTrackingNode::new(Rc::new(Cell::new(0)))));
    let reject_gen_2 = applier.node_generation(reject_node_2);
    let live_node = applier.create(Box::new(UnmountTrackingNode::new(Rc::new(Cell::new(0)))));
    let live_gen = applier.node_generation(live_node);

    host.begin_pass(SlotPassMode::Compose, &folds);
    host.with_write_session(|session| {
        for (idx, (nid, ngen, drops)) in [
            (reject_node_1, reject_gen_1, Rc::clone(&drops_1)),
            (reject_node_2, reject_gen_2, Rc::clone(&drops_2)),
        ]
        .into_iter()
        .enumerate()
        {
            begin_keyed(session, Key(700), Key(idx as u64), None);
            let _: ValueSlotId = session.value_slot_with_kind(
                PayloadKind::Internal,
                crate::slot::BRANCH_PATH_ROOT,
                || DropTracker(drops),
            );
            session.record_node_with_parent(nid, ngen, None, crate::slot::BRANCH_PATH_ROOT);
            session.finish_group_body();
            session.end_group();
        }
    });
    host.finish_pass(&mut applier).expect("initial pass");

    host.begin_pass(SlotPassMode::Compose, &folds);
    host.with_write_session(|session| {
        begin_keyed(session, Key(701), Key(10), None);
        begin_keyed(session, Key(702), Key(11), None);
        session.finish_group_body();
        session.end_group();
        session.finish_group_body();
        session.end_group();
    });
    let finished_detach = host
        .finish_pass(&mut applier)
        .expect("detach pass finishes");
    assert_eq!(
        finished_detach.detached_root_children.len(),
        2,
        "must detach both subtrees"
    );

    FailedFinishFixture {
        host,
        folds,
        applier,
        detached: finished_detach.detached_root_children,
        drops_1,
        drops_2,
        reject_node_1,
        reject_node_2,
        live_node,
        live_gen,
    }
}

#[test]
fn failed_finish_pass_keeps_active_pass_guard_and_pending_cleanup_for_clean_next_pass() {
    let mut fx = setup_failed_finish_fixture();

    fx.host.begin_pass(SlotPassMode::Compose, &fx.folds);
    let mut iter = fx.detached.into_iter();
    let reject_1 = iter.next().expect("first rejected subtree");
    let reject_2 = iter.next().expect("second rejected subtree");
    fx.host.with_write_session(|session| {
        session.state.queue_rejected_restore_subtree(reject_1);
        session.state.queue_rejected_restore_subtree(reject_2);
        begin_keyed(session, Key(701), Key(10), None);
        begin_keyed(session, Key(702), Key(11), None);
        begin_keyed(session, Key(703), Key(12), None);
        session.record_node_with_parent(
            fx.live_node,
            fx.live_gen,
            None,
            crate::slot::BRANCH_PATH_ROOT,
        );
        session.finish_group_body();
        session.end_group();
    });

    let mut failing_applier = RemoveFailingApplier;
    let Err(err) = fx.host.finish_pass(&mut failing_applier) else {
        panic!("failing remove must fail finish_pass");
    };
    assert!(
        matches!(err, NodeError::MissingContext { .. }),
        "unexpected error: {err:?}"
    );
    assert!(
        fx.host.has_active_pass(),
        "finish_pass error must keep active_pass live so SlotHostPassGuard abandons it"
    );

    fx.host.abandon_active_pass();
    assert!(!fx.host.has_active_pass(), "abandon must end active_pass");
    assert_eq!(
        fx.host.borrow().validate(),
        Ok(()),
        "abandoned pass must leave the slot table valid with deferred ancestor deltas flushed"
    );

    fx.host.begin_pass(SlotPassMode::Compose, &fx.folds);
    fx.host.with_write_session(|session| {
        begin_keyed(session, Key(701), Key(10), None);
        begin_keyed(session, Key(702), Key(11), None);
        begin_keyed(session, Key(703), Key(12), None);
        session.record_node_with_parent(
            fx.live_node,
            fx.live_gen,
            None,
            crate::slot::BRANCH_PATH_ROOT,
        );
        for _ in 0..3 {
            session.finish_group_body();
            session.end_group();
        }
    });
    let finished3 = fx
        .host
        .finish_pass(&mut fx.applier)
        .expect("next pass finishes cleanly");
    assert!(finished3.detached_root_children.is_empty());
    fx.host.flush_pending_drops();
    assert_eq!(
        fx.host.borrow().validate(),
        Ok(()),
        "table must stay valid after retry pass"
    );
    assert_eq!(
        fx.host.debug_stats().detached_anchor_count,
        0,
        "both rejected subtrees must have invalidated their detached anchors"
    );
    assert_eq!(fx.drops_1.get(), 1, "first rejected resource drops once");
    assert_eq!(fx.drops_2.get(), 1, "second rejected resource drops once");
    assert!(fx.applier.get_mut(fx.reject_node_1).is_err());
    assert!(fx.applier.get_mut(fx.reject_node_2).is_err());
    assert!(fx.applier.get_mut(fx.live_node).is_ok());
}
