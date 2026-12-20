use super::*;

fn emit_counted_tail(session: &mut SlotWriteSession<'_>, parent_key: Key, child_key: Key) {
    begin_keyed(session, parent_key, Key(999), None);
    for i in 0..1200u64 {
        begin_keyed(session, child_key, Key(i), None);
        let _: ValueSlotId = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || i,
        );
        session.finish_group_body();
        session.end_group();
    }
    session.finish_group_body();
    session.end_group();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiblingExpectation {
    Initial,
    Reused,
}

fn emit_four_old_siblings(
    session: &mut SlotWriteSession<'_>,
    expect: SiblingExpectation,
) -> AnchorId {
    let mut first_anchor = AnchorId::INVALID;
    for i in 0..4u64 {
        let started = begin_keyed(session, Key(20), Key(i), None);
        if i == 0 {
            first_anchor = started.anchor;
        }
        if expect == SiblingExpectation::Reused {
            assert_eq!(started.kind, GroupStartKind::Reused);
        }
        let _: ValueSlotId = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || i,
        );
        session.finish_group_body();
        session.end_group();
    }
    first_anchor
}

#[test]
fn park_threshold_trips_inside_second_sibling_cuts_at_tail_not_open_sibling() {
    let mut harness = SlotHarness::new();
    let mut old_0_anchor = AnchorId::INVALID;

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_keyed(session, Key(10), Key(1), None);
        old_0_anchor = emit_four_old_siblings(session, SiblingExpectation::Initial);
        emit_counted_tail(session, Key(30), Key(31));
        session.finish_group_body();
        session.end_group();
    });
    harness.finish_pass();

    harness.begin_pass(SlotPassMode::Compose);
    {
        let mut session = harness
            .table
            .write_session(&mut harness.lifecycle, &mut harness.state);
        begin_keyed(&mut session, Key(10), Key(1), None);

        begin_keyed(&mut session, Key(40), Key(1), None);
        let _: ValueSlotId = session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 101u64,
        );
        session.finish_group_body();
        session.end_group();
        assert!(
            !session.table.insert_run_is_parked(),
            "first sibling with 2 inserts must not park yet"
        );

        let new_2 = begin_keyed(&mut session, Key(41), Key(2), None);
        for val in [102u64, 103] {
            let _: ValueSlotId = session.value_slot_with_kind(
                PayloadKind::Internal,
                crate::slot::BRANCH_PATH_ROOT,
                || val,
            );
        }
        assert!(
            session.table.insert_run_is_parked(),
            "parking must trip once inserts inside second sibling reach MIN_PARK_INSERTS"
        );
        let front_anchor = session
            .table
            .front_parked_group()
            .expect("parked tail front group")
            .anchor;
        assert_eq!(
            front_anchor, old_0_anchor,
            "park cut must start at old-0 and never pull open new-2 into the parked tail"
        );
        assert!(
            session.table.active_group_index(new_2.anchor).is_some(),
            "open new-2 sibling must remain active in prefix"
        );
        session.finish_group_body();
        session.end_group();

        emit_four_old_siblings(&mut session, SiblingExpectation::Reused);
        emit_counted_tail(&mut session, Key(30), Key(31));
        session.finish_group_body();
        session.end_group();
    }
    harness.finish_pass();
}

struct DetachParkFixture {
    harness: SlotHarness,
    prefix_movable: GroupKey,
    deep_movable: GroupKey,
    parked_scope: RecomposeScope,
    parked_anchor: AnchorId,
    parked_val: ValueSlotId,
    parked_stored: usize,
}

fn build_detach_park_fixture() -> DetachParkFixture {
    let mut harness = SlotHarness::new();
    let prefix_movable = GroupKey::new(crate::slot::MOVABLE_STATIC_KEY, Some(Key(5001)), 0);
    let deep_movable = GroupKey::new(crate::slot::MOVABLE_STATIC_KEY, Some(Key(5002)), 0);
    let parked_scope = labeled_scope(77);
    let mut parked_anchor = AnchorId::INVALID;
    let mut parked_val = None;

    harness.begin_pass(SlotPassMode::Compose);
    harness.session(|session| {
        begin_keyed(session, Key(100), Key(1), None);
        begin_keyed(session, Key(101), Key(1), None);
        let _: GroupStart<ActiveGroupId> = session.begin_group(prefix_movable, None, None);
        session.finish_group_body();
        session.end_group();
        session.finish_group_body();
        session.end_group();

        for i in 0..4u64 {
            begin_keyed(session, Key(102), Key(i), None);
            begin_keyed(session, Key(103), Key(i), None);
            session.finish_group_body();
            session.end_group();
            session.finish_group_body();
            session.end_group();
        }

        let target = begin_keyed(session, Key(104), Key(1), None);
        parked_anchor = target.anchor;
        session.set_group_scope(target.group, parked_scope.clone());
        parked_val = Some(session.value_slot_with_kind(
            PayloadKind::Internal,
            crate::slot::BRANCH_PATH_ROOT,
            || 42u32,
        ));
        session.finish_group_body();
        session.end_group();

        begin_keyed(session, Key(105), Key(1), None);
        let _: GroupStart<ActiveGroupId> = session.begin_group(deep_movable, None, None);
        session.finish_group_body();
        session.end_group();
        session.finish_group_body();
        session.end_group();

        emit_counted_tail(session, Key(106), Key(107));
        session.finish_group_body();
        session.end_group();
    });
    harness.finish_pass();

    let parked_stored = harness
        .table
        .active_group_index(parked_anchor)
        .expect("parked anchor active before pass 2");
    DetachParkFixture {
        harness,
        prefix_movable,
        deep_movable,
        parked_scope,
        parked_anchor,
        parked_val: parked_val.expect("parked value slot"),
        parked_stored,
    }
}

#[test]
fn detach_only_park_prevents_anchor_collision_and_avoids_settling_prefix_movable() {
    let mut fx = build_detach_park_fixture();

    fx.harness.begin_pass(SlotPassMode::Compose);
    {
        let mut session = fx
            .harness
            .table
            .write_session(&mut fx.harness.lifecycle, &mut fx.harness.state);
        begin_keyed(&mut session, Key(100), Key(1), None);

        begin_keyed(&mut session, Key(101), Key(1), None);
        let _: GroupStart<ActiveGroupId> = session.begin_group(fx.prefix_movable, None, None);
        session.finish_group_body();
        session.end_group();
        session.finish_group_body();
        session.end_group();

        for i in 0..4u64 {
            begin_keyed(&mut session, Key(102), Key(i), None);
            let res = session.finish_group_body();
            assert_eq!(res.detached_children.len(), 1);
            for sub in res.detached_children {
                session.table.invalidate_detached_subtree_anchors(&sub);
                session.lifecycle.queue_subtree_disposal(sub);
            }
            session.end_group();
        }
        assert!(
            session.table.insert_run_is_parked(),
            "4 detaches before 1200-group tail must trigger detach-only park"
        );

        begin_keyed(&mut session, Key(108), Key(1), None);
        for i in 0..16u64 {
            begin_keyed(&mut session, Key(109), Key(i), None);
            session.finish_group_body();
            session.end_group();
        }
        assert!(
            session.table.group_count() > fx.parked_stored,
            "active prefix must grow past parked anchor's stored index"
        );

        assert_eq!(
            session.table.active_group_index(fx.parked_anchor),
            None,
            "parked anchor must not collide with active prefix group"
        );
        assert_eq!(
            session.table.active_group_for_scope(&fx.parked_scope),
            None,
            "parked scope must not collide with active prefix group"
        );
        assert!(
            matches!(
                session.table.try_value_at::<u32>(fx.parked_val, None),
                Err(ValueSlotError::InactiveOwner { .. })
            ),
            "parked value lookup must report InactiveOwner, not collide with prefix group"
        );

        assert!(
            matches!(
                session.movable_attachment(fx.prefix_movable),
                crate::slot::MovableAttachment::AttachedElsewhereInHost
            ),
            "prefix movable must be recognized as attached elsewhere"
        );
        assert!(
            session.table.insert_run_is_parked(),
            "looking up a prefix movable must keep the parked tail parked"
        );

        assert!(
            matches!(
                session.movable_attachment(fx.deep_movable),
                crate::slot::MovableAttachment::AttachedElsewhereInHost
            ),
            "deep parked movable must settle and report attached elsewhere"
        );
        assert!(
            !session.table.insert_run_is_parked(),
            "looking up a deep parked movable must settle the parked tail"
        );

        session.finish_group_body();
        session.end_group();
        session.finish_group_body();
        session.end_group();
    }
    fx.harness.finish_pass();
}
