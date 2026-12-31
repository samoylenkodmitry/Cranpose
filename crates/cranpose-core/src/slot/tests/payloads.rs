use super::*;

fn compose_single_i32_value_slot(harness: &mut SlotHarness, key: Key, value: i32) -> ValueSlotId {
    harness.begin_pass(SlotPassMode::Compose);
    let slot = harness.session(|session| {
        begin_unkeyed(session, key, None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || value,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();
    slot
}

#[test]
fn slot_storage_ids_do_not_use_process_global_counter() {
    let source = include_str!("../table.rs");
    assert!(!source.contains("NEXT_SLOT_STORAGE_ID"));
    assert!(!source.contains("fetch_add(1, Ordering::Relaxed)"));
}

#[test]
fn payload_records_store_semantic_payload_kinds() {
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, Key(52), None);
        let _remembered = session.remember(crate::slot::BRANCH_PATH_ROOT, || 17_i32);
        let _param_slot = session.value_slot_with_kind(
            PayloadKind::Param,
            crate::slot::BRANCH_PATH_ROOT,
            crate::ParamState::<i32>::default,
        );
        let _callback_slot = session.value_slot_with_kind(
            PayloadKind::Param,
            crate::slot::BRANCH_PATH_ROOT,
            crate::CallbackHolder::<dyn FnMut()>::new,
        );
        let _return_slot = session.value_slot_with_kind(
            PayloadKind::Return,
            crate::slot::BRANCH_PATH_ROOT,
            crate::ReturnSlot::<i32>::default,
        );
        let _effect_slot = session.remember_with_kind(
            PayloadKind::Effect,
            crate::slot::BRANCH_PATH_ROOT,
            crate::DisposableEffectState::default,
        );
        let _type_named_internal_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            crate::ReturnSlot::<i32>::default,
        );
        let _internal_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 99_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();

    let payload_kinds = harness
        .table
        .group_payload_records_at(0)
        .map(PayloadRecord::kind)
        .collect::<Vec<_>>();

    assert_eq!(
        payload_kinds,
        vec![
            PayloadKind::Remember,
            PayloadKind::Param,
            PayloadKind::Param,
            PayloadKind::Return,
            PayloadKind::Effect,
            PayloadKind::Internal,
            PayloadKind::Internal,
        ]
    );
}

#[test]
fn payload_cleanup_with_stale_owner_anchor_does_not_panic() {
    const GROUP_KEY: u64 = 52_001;

    let mut harness = SlotHarness::new();
    let _slot = compose_single_i32_value_slot(&mut harness, Key(GROUP_KEY), 17);
    let owner = harness.table.groups[0].anchor;

    harness.table.anchors.mark_detached(owner);

    assert!(
        harness
            .table
            .remove_payload_tail_at_cursor(owner, 0)
            .is_empty()
    );
    harness
        .table
        .refresh_group_payload_anchor_locations(owner, 0);

    assert_eq!(harness.table.total_payload_count(), 1);
}

#[test]
fn value_payload_insertion_rejects_exhausted_anchor_ids_without_mutating() {
    const GROUP_KEY: u64 = 52_003;

    let mut harness = SlotHarness::new();
    harness.begin_pass(SlotPassMode::Compose);
    let owner = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        session
            .state
            .group_stack
            .last()
            .expect("test group frame should be active")
            .group_anchor
    });
    harness
        .table
        .set_next_payload_anchor_for_test(u32::MAX as usize + 1);

    let payload = harness
        .table
        .insert_value_payload(owner, 0, PayloadKind::Internal, 17_i32);

    assert_eq!(payload, PayloadAnchor::INVALID);
    assert!(harness.table.group_payload_records_at(0).next().is_none());
    assert_eq!(harness.table.total_payload_count(), 0);
    let result = harness.session(|session| {
        let result = session.finish_group_body();
        session.end_group();
        result
    });
    assert!(result.detached_children.is_empty());
    harness.finish_pass();
}

#[test]
fn payload_location_refresh_ignores_corrupt_group_payload_range() {
    const GROUP_KEY: u64 = 52_004;

    let mut harness = SlotHarness::new();
    let _slot = compose_single_i32_value_slot(&mut harness, Key(GROUP_KEY), 17);
    let owner = harness.table.groups[0].anchor;

    harness.table.groups[0].payload_start = u32::MAX;

    harness
        .table
        .refresh_group_payload_anchor_locations(owner, 0);
    assert!(harness.table.group_payload_records_at(0).next().is_none());
    assert_eq!(harness.table.total_payload_count(), 1);
}

#[test]
fn appended_value_slots_activate_immediately_without_suffix_refresh() {
    const GROUP_KEY: u64 = 53;

    let mut harness = SlotHarness::new();
    let before = harness.table.debug_stats().mutation;

    harness.begin_pass(SlotPassMode::Compose);
    let slots = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let first = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 10_i32,
        );
        let remembered = session.remember(crate::slot::BRANCH_PATH_ROOT, || 20_i32);
        let third = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 30_i32,
        );
        assert_eq!(
            *session.table.read_value::<i32>(first),
            10,
            "appended slot must be readable immediately before finish_group_body"
        );
        assert_eq!(
            *session.table.read_value::<i32>(third),
            30,
            "last appended slot must be readable immediately before finish_group_body"
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        (first, remembered, third)
    });
    harness.finish_pass();

    let after = harness.table.debug_stats();
    assert_eq!(after.active_payload_anchor_count, 3);
    assert_eq!(
        after.mutation.payload_location_refresh_count - before.payload_location_refresh_count,
        0,
        "appending payloads at the end shifts no sibling indices and needs no suffix refresh"
    );
    assert_eq!(*harness.table.read_value::<i32>(slots.0), 10);
    assert_eq!(slots.1.with(|value| *value), 20);
    assert_eq!(*harness.table.read_value::<i32>(slots.2), 30);
}

#[test]
fn payload_tail_removal_does_not_refresh_empty_suffix() {
    const GROUP_KEY: u64 = 55;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let _first = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 10_i32,
        );
        let _second = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 20_i32,
        );
        let _third = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 30_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();

    let before = harness.table.debug_stats().mutation;

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let _first = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 0_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
    });
    harness.finish_pass();

    let after = harness.table.debug_stats().mutation;
    assert_eq!(
        after.payload_location_refresh_count - before.payload_location_refresh_count,
        0
    );
    assert_eq!(harness.table.debug_stats().active_payload_anchor_count, 1);
}

#[test]
fn payload_kind_updates_when_same_type_slot_changes_semantics() {
    const GROUP_KEY: u64 = 54;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let first_slot = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let slot =
            session
                .value_slot_with_kind(PayloadKind::Param, crate::slot::BRANCH_PATH_ROOT, || 7_i32);
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();
    assert_eq!(
        harness
            .table
            .group_payload_record_at(0, 0)
            .expect("test payload should resolve")
            .kind(),
        PayloadKind::Param
    );

    harness.begin_pass(SlotPassMode::Compose);
    let second_slot = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Return,
            crate::slot::BRANCH_PATH_ROOT,
            || 9_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    assert_eq!(first_slot, second_slot);
    assert_eq!(
        harness
            .table
            .group_payload_record_at(0, 0)
            .expect("test payload should resolve")
            .kind(),
        PayloadKind::Return
    );
    assert_eq!(*harness.table.read_value::<i32>(second_slot), 7);
}

#[test]
fn second_identical_composition_reuses_group_and_value() {
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let first_slot = harness.session(|session| {
        begin_unkeyed(session, Key(11), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 10_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();
    harness.table.write_value(first_slot, 99_i32);

    harness.begin_pass(SlotPassMode::Compose);
    let (kind, second_slot) = harness.session(|session| {
        let started = begin_unkeyed(session, Key(11), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 0_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        (started.kind, slot)
    });
    harness.finish_pass();

    assert_eq!(kind, GroupStartKind::Reused);
    assert_eq!(second_slot, first_slot);
    assert_eq!(*harness.table.read_value::<i32>(second_slot), 99);
}

#[test]
fn read_value_mut_updates_existing_slot_in_place() {
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let slot = harness.session(|session| {
        begin_unkeyed(session, Key(12), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 5_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    *harness.table.value_at_mut::<i32>(slot, None) = 77;

    assert_eq!(*harness.table.read_value::<i32>(slot), 77);
}

#[test]
fn same_table_value_slot_read_write_respects_storage_identity() {
    let mut harness = SlotHarness::new();

    let slot = compose_single_i32_value_slot(&mut harness, Key(17), 21);

    assert_eq!(slot.storage_id(), harness.table.storage_id());
    assert_eq!(*harness.table.read_value::<i32>(slot), 21);
    harness.table.write_value(slot, 34_i32);
    assert_eq!(*harness.table.read_value::<i32>(slot), 34);
}

#[test]
fn cross_table_value_slot_read_reports_foreign_table_before_anchor_resolution() {
    let mut first = SlotHarness::new();
    let first_slot = compose_single_i32_value_slot(&mut first, Key(18), 55);

    let mut second = SlotHarness::new();
    let second_slot = compose_single_i32_value_slot(&mut second, Key(20), 89);

    assert_eq!(first_slot.anchor(), second_slot.anchor());
    assert_ne!(first_slot.storage_id(), second_slot.storage_id());
    assert_eq!(
        second.table.try_value_at::<i32>(first_slot, None),
        Err(ValueSlotError::ForeignTable {
            table_storage_id: second.table.storage_id(),
            slot_storage_id: first_slot.storage_id(),
        })
    );
    assert_eq!(*first.table.read_value::<i32>(first_slot), 55);
    assert_eq!(*second.table.read_value::<i32>(second_slot), 89);
}

#[test]
fn cross_table_value_slot_write_reports_foreign_table_before_anchor_resolution() {
    let mut first = SlotHarness::new();
    let first_slot = compose_single_i32_value_slot(&mut first, Key(21), 55);

    let mut second = SlotHarness::new();
    let second_slot = compose_single_i32_value_slot(&mut second, Key(22), 89);

    assert_eq!(first_slot.anchor(), second_slot.anchor());
    assert_ne!(first_slot.storage_id(), second_slot.storage_id());
    assert_eq!(
        second.table.try_write_value(first_slot, 144_i32),
        Err(ValueSlotError::ForeignTable {
            table_storage_id: second.table.storage_id(),
            slot_storage_id: first_slot.storage_id(),
        })
    );
    assert_eq!(*first.table.read_value::<i32>(first_slot), 55);
    assert_eq!(*second.table.read_value::<i32>(second_slot), 89);
}

#[test]
fn a_value_slot_of_a_dropped_table_is_foreign_to_later_tables() {
    let mut first = SlotHarness::new();
    let first_slot = compose_single_i32_value_slot(&mut first, Key(23), 55);
    drop(first);

    // Kept at once, the tables take many of the allocations the dropped one
    // gave back.
    let later: Vec<SlotTable> = (0..64).map(|_| SlotTable::new()).collect();
    for table in &later {
        assert!(matches!(
            table.try_value_at::<i32>(first_slot, None),
            Err(ValueSlotError::ForeignTable { .. })
        ));
    }
}

#[test]
fn read_value_type_mismatch_panics_consistently() {
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let slot = harness.session(|session| {
        begin_unkeyed(session, Key(15), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 5_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    let mismatch_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<u32>(slot);
    }));
    assert!(
        mismatch_read.is_err(),
        "typed value-slot reads must fail on a type mismatch"
    );
}

#[test]
fn value_slot_type_change_inserts_fresh_and_trims_the_stale_slot() {
    const GROUP_KEY: u64 = 16;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let old_slot = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 5_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    let replacement_slot = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 7_u32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    assert_ne!(replacement_slot.anchor(), old_slot.anchor());
    assert_eq!(harness.table.group_payload_len_at(0), 1);
    assert_eq!(*harness.table.read_value::<u32>(replacement_slot), 7);

    let stale_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(old_slot);
    }));
    assert!(
        stale_read.is_err(),
        "replaced value slot handles must fail instead of reading the replacement"
    );
}

#[test]
fn value_slot_type_replacement_recovers_stale_payload_anchor_record() {
    const GROUP_KEY: u64 = 58;

    let mut harness = SlotHarness::new();
    let first_slot = compose_single_i32_value_slot(&mut harness, Key(GROUP_KEY), 7);
    let stale_anchor = harness.table.payload_anchor_at(0, 0);
    assert_eq!(first_slot.anchor(), stale_anchor);
    assert!(harness.table.payload_anchors.invalidate(stale_anchor));

    harness.begin_pass(SlotPassMode::Compose);
    let second_slot = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 11_u32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    assert_ne!(
        second_slot.anchor(),
        stale_anchor,
        "stale payload anchor records must be replaced with a fresh active anchor"
    );
    assert_eq!(
        harness.table.payload_anchor_active_location(stale_anchor),
        None
    );
    assert_eq!(
        harness
            .table
            .payload_anchor_active_location(second_slot.anchor()),
        Some((harness.table.groups[0].anchor, 0))
    );
    assert_eq!(*harness.table.read_value::<u32>(second_slot), 11);
}

#[test]
fn disposed_value_slot_handle_does_not_alias_new_slot() {
    const OLD_KEY: u64 = 13;
    const NEW_KEY: u64 = 14;

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let old_slot = harness.session(|session| {
        begin_unkeyed(session, Key(OLD_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 5_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    harness.finish_pass();
    assert!(harness.table.groups.is_empty());
    harness.table.compact_payload_anchor_registry_storage(None);

    harness.begin_pass(SlotPassMode::Compose);
    let new_slot = harness.session(|session| {
        begin_unkeyed(session, Key(NEW_KEY), None);
        let slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 77_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();

    assert_eq!(new_slot.anchor().id(), old_slot.anchor().id());
    assert_ne!(
        new_slot.anchor().generation(),
        old_slot.anchor().generation()
    );
    assert_eq!(*harness.table.read_value::<i32>(new_slot), 77);

    let stale_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(old_slot);
    }));
    assert!(
        stale_read.is_err(),
        "disposed value slot handles must fail cleanly instead of aliasing a new slot"
    );
}

#[test]
fn removed_payload_tail_invalidates_value_slot_handle() {
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (first_slot, removed_slot) = harness.session(|session| {
        begin_unkeyed(session, Key(19), None);
        let first_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 1_i32,
        );
        let removed_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 2_i32,
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        (first_slot, removed_slot)
    });
    harness.finish_pass();

    let owner = harness.table.groups[0].anchor;
    let removed = harness.table.remove_payload_tail_at_cursor(owner, 1);
    assert_eq!(removed.len(), 1);

    assert_eq!(*harness.table.read_value::<i32>(first_slot), 1);
    let removed_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(removed_slot);
    }));
    assert!(
        removed_read.is_err(),
        "removed payload tail handles must fail cleanly after invalidation"
    );
    assert_eq!(harness.table.validate(), Ok(()));
}

#[test]
fn recomposition_removes_tail_payloads_and_nodes_together() {
    const GROUP_KEY: u64 = 59;
    const FIRST_NODE: NodeId = NodeId(590);
    const SECOND_NODE: NodeId = NodeId(591);

    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (first_slot, removed_slot) = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let first_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 1_i32,
        );
        let removed_slot = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 2_i32,
        );
        session.record_node_with_parent(FIRST_NODE, 1, None, crate::slot::BRANCH_PATH_ROOT);
        session.record_node_with_parent(SECOND_NODE, 1, None, crate::slot::BRANCH_PATH_ROOT);
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        assert!(result.direct_nodes.is_empty());
        session.end_group();
        (first_slot, removed_slot)
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    let direct_nodes = harness.session(|session| {
        begin_unkeyed(session, Key(GROUP_KEY), None);
        let first_slot_after = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 0_i32,
        );
        assert_eq!(first_slot_after, first_slot);
        let recorded =
            session.record_node_with_parent(FIRST_NODE, 1, None, crate::slot::BRANCH_PATH_ROOT);
        assert_eq!(
            recorded,
            NodeSlotUpdate::Reused {
                id: FIRST_NODE,
                generation: 1,
            },
        );
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        result.direct_nodes
    });
    harness.finish_pass();

    assert_eq!(
        direct_nodes.iter().map(|node| node.id).collect::<Vec<_>>(),
        vec![SECOND_NODE]
    );
    assert_eq!(harness.table.group_payload_len_at(0), 1);
    assert_eq!(harness.table.group_node_len_at(0), 1);
    assert_eq!(*harness.table.read_value::<i32>(first_slot), 1);
    let removed_read = panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = harness.table.read_value::<i32>(removed_slot);
    }));
    assert!(
        removed_read.is_err(),
        "tail payload removal must invalidate the removed value slot"
    );
    assert_eq!(harness.table.group_node_record_at(0, 0).id(), FIRST_NODE);
    assert_eq!(harness.table.validate(), Ok(()));
}

#[test]
fn a_slot_reused_from_a_different_source_location_reinitializes() {
    let mut harness = SlotHarness::new();
    let source_a = 0xA11A_u64;
    let source_b = 0xB22B_u64;

    harness.begin_pass(SlotPassMode::Compose);
    let first = harness.session(|session| {
        begin_unkeyed(session, Key(91), None);
        let slot = session.value_slot_with_kind(PayloadKind::Internal, Key(source_a), || 41_i32);
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();
    assert_eq!(*harness.table.read_value::<i32>(first), 41);

    harness.begin_pass(SlotPassMode::Compose);
    let second = harness.session(|session| {
        begin_unkeyed(session, Key(91), None);
        let slot = session.value_slot_with_kind(PayloadKind::Internal, Key(source_b), || 43_i32);
        let result = session.finish_group_body();
        assert!(result.detached_children.is_empty());
        session.end_group();
        slot
    });
    harness.finish_pass();
    assert_eq!(
        *harness.table.read_value::<i32>(second),
        43,
        "a same-typed slot recorded at another source must not be adopted"
    );
}

#[test]
fn group_payload_record_lookup_returns_none_outside_the_group() {
    let mut table = composed_group_with_value_and_node_table(Key(55));

    assert!(table.group_payload_record_at(0, 0).is_some());
    assert!(table.group_payload_record_at(0, 1).is_none());
    assert!(table.group_payload_record_at(1, 0).is_none());
    assert!(table.group_payload_record_at_mut(0, 1).is_none());
    assert!(table.group_payload_record_at_mut(1, 0).is_none());
    assert_eq!(table.group_payload_records_at(0).count(), 1);
    assert_eq!(table.group_payload_records_at(1).count(), 0);
}

fn slab_slot<'a, T: 'static>(
    session: &'a mut SlotWriteSession<'_>,
    key: u64,
    init: impl FnOnce() -> T,
) -> (ValueSlotId, &'a mut T) {
    let mut make = crate::slot::payload_make_slab(init);
    let mut payload = crate::slot::PayloadInit::new::<T>(Key(key), &mut make);
    let (slot, _, value) = session.value_slot_and_value::<T>(PayloadKind::Param, &mut payload);
    (slot, value)
}

#[test]
fn slab_backed_value_slots_survive_compaction_and_disposal() {
    use std::{cell::RefCell, rc::Rc};

    struct DropOrder {
        id: u32,
        log: Rc<RefCell<Vec<u32>>>,
    }

    impl Drop for DropOrder {
        fn drop(&mut self) {
            self.log.borrow_mut().push(self.id);
        }
    }

    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut harness = SlotHarness::new();

    harness.begin_pass(SlotPassMode::Compose);
    let (slot_a, slot_b, drop_1, drop_2) = harness.session(|session| {
        begin_unkeyed(session, Key(700), None);
        let (slot_a, val_a) = slab_slot(session, 1, || 10_i32);
        *val_a = 11;
        let log_1 = Rc::clone(&dropped);
        let (drop_1, _) = slab_slot(session, 2, move || DropOrder { id: 1, log: log_1 });
        let (slot_b, val_b) = slab_slot(session, 3, || 20_i32);
        *val_b = 22;
        let log_2 = Rc::clone(&dropped);
        let (drop_2, _) = slab_slot(session, 4, move || DropOrder { id: 2, log: log_2 });
        let _ = session.finish_group_body();
        session.end_group();
        (slot_a, slot_b, drop_1, drop_2)
    });
    harness.finish_pass();

    assert_eq!(*harness.table.read_value::<i32>(slot_a), 11, "first slot");
    assert_eq!(*harness.table.read_value::<i32>(slot_b), 22, "second slot");
    assert_eq!(
        harness.table.read_value::<DropOrder>(drop_1).id,
        1,
        "drop 1"
    );
    assert_eq!(
        harness.table.read_value::<DropOrder>(drop_2).id,
        2,
        "drop 2"
    );

    // Recompose keeping only `slot_b` and `drop_2` to leave free holes, then compact.
    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_unkeyed(session, Key(700), None);
        let (reused_b, val_b) = slab_slot(session, 3, || 99_i32);
        assert_eq!(reused_b, slot_b, "surviving i32 slot keeps identity");
        *val_b = 33;
        let log_unused = Rc::clone(&dropped);
        let (reused_d2, _) = slab_slot(session, 4, move || DropOrder {
            id: 99,
            log: log_unused,
        });
        assert_eq!(reused_d2, drop_2, "surviving DropOrder slot keeps identity");
        let _ = session.finish_group_body();
        session.end_group();
    });
    harness.finish_pass();
    assert_eq!(*dropped.borrow(), vec![1], "removed DropOrder drops once");

    harness.table.compact_storage();
    assert_eq!(
        *harness.table.read_value::<i32>(slot_b),
        33,
        "after compact"
    );
    *harness.table.value_at_mut::<i32>(slot_b, None) = 44;
    assert_eq!(
        *harness.table.read_value::<i32>(slot_b),
        44,
        "mut after compact"
    );
    assert_eq!(
        harness.table.read_value::<DropOrder>(drop_2).id,
        2,
        "drop 2 after compact"
    );

    let mut drops = harness.table.take_all_drops();
    while let Some(item) = drops.pop() {
        item.dispose();
    }
    assert_eq!(
        *dropped.borrow(),
        vec![1, 2],
        "disposal drops surviving DropOrder"
    );
}
