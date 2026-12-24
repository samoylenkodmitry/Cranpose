use super::*;
use crate::{TestRuntime, collections::map::HashSet};

#[test]
fn active_slot_for_node_excludes_reusable_and_unknown_nodes() {
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(7);
    assert_eq!(state.active_slot_for_node(NodeId(42)), None);
    state.register_active(slot, &[NodeId(42)], &[]);
    assert_eq!(state.active_slot_for_node(NodeId(42)), Some(slot));
    assert_eq!(state.active_slot_for_node(NodeId(43)), None);
    state.begin_pass();
    assert_eq!(state.active_slot_for_node(NodeId(42)), Some(slot));
    state.finish_pass();
    assert_eq!(state.active_slot_for_node(NodeId(42)), None);
}

struct RetainEvenPolicy;

impl SlotReusePolicy for RetainEvenPolicy {
    fn get_slots_to_retain(&self, active: &[SlotId]) -> HashSet<SlotId> {
        active
            .iter()
            .copied()
            .filter(|slot| slot.raw() % 2 == 0)
            .collect()
    }

    fn are_compatible(&self, existing: TypedSlot, requested: TypedSlot) -> bool {
        existing.id == requested.id
    }
}

struct ParityPolicy;

impl SlotReusePolicy for ParityPolicy {
    fn are_compatible(&self, existing: TypedSlot, requested: TypedSlot) -> bool {
        existing.id.raw() % 2 == requested.id.raw() % 2
    }
}

struct SameTypeRejectsCrossSlotPolicy;

impl SlotReusePolicy for SameTypeRejectsCrossSlotPolicy {
    fn are_compatible(&self, existing: TypedSlot, requested: TypedSlot) -> bool {
        existing.id == requested.id
    }
}

#[test]
fn exact_reuse_wins() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.dispose_or_reuse_starting_from_index(0);
    assert_eq!(state.reusable(), &[NodeId(10)]);
    let reused = state.take_node_from_reusables(SlotId::new(1));
    assert_eq!(
        reused,
        Some((NodeId(10), false)),
        "exact-slot reuse is not a rebinding"
    );
}

#[test]
fn policy_based_compatibility() {
    let mut state = SubcomposeState::new(Box::new(ParityPolicy));
    state.register_active(SlotId::new(2), &[NodeId(42)], &[]);
    state.dispose_or_reuse_starting_from_index(0);
    assert_eq!(state.reusable(), &[NodeId(42)]);
    let reused = state.take_node_from_reusables(SlotId::new(4));
    assert_eq!(
        reused,
        Some((NodeId(42), true)),
        "cross-slot reuse rebinds the subtree"
    );
}

#[test]
fn dispose_or_reuse_respects_policy() {
    let mut state = SubcomposeState::new(Box::new(RetainEvenPolicy));
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(11)], &[]);
    let disposed = state.dispose_or_reuse_starting_from_index(0);
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.reusable(), &[NodeId(10)]);
    assert_eq!(state.reusable_count, 1);
}

#[test]
fn dispose_from_middle_moves_trailing_slots() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(20)], &[]);
    state.register_active(SlotId::new(3), &[NodeId(30)], &[]);
    let disposed = state.dispose_or_reuse_starting_from_index(2);
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.reusable(), &[NodeId(30)]);
    assert_eq!(state.reusable_count, 1);
    assert!(
        state
            .dispose_or_reuse_starting_from_index(5)
            .nodes()
            .is_empty()
    );
}

#[test]
fn incompatible_reuse_is_rejected() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.dispose_or_reuse_starting_from_index(0);
    assert_eq!(state.take_node_from_reusables(SlotId::new(2)), None);
    assert_eq!(state.reusable(), &[NodeId(10)]);
}

#[test]
fn reordering_keyed_children_preserves_nodes() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(1), &[NodeId(11)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(22)], &[]);
    state.register_active(SlotId::new(3), &[NodeId(33)], &[]);

    let disposed = state.dispose_or_reuse_starting_from_index(0);
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.reusable().len(), 3);

    let reordered = [SlotId::new(3), SlotId::new(1), SlotId::new(2)];
    let mut reused_nodes = Vec::new();
    for slot in reordered {
        let (node, _rebound) = state
            .take_node_from_reusables(slot)
            .expect("expected node for reordered slot");
        reused_nodes.push(node);
        state.register_active(slot, &[node], &[]);
    }

    assert_eq!(reused_nodes, vec![NodeId(33), NodeId(11), NodeId(22)]);
    assert!(state.reusable().is_empty());
    assert_eq!(state.reusable_count, 0);
}

#[test]
fn removing_slots_deactivates_scopes() {
    let runtime = TestRuntime::new();
    let scope_a = RecomposeScope::new_for_test(runtime.handle());
    let scope_b = RecomposeScope::new_for_test(runtime.handle());

    let mut state = SubcomposeState::default();
    state.register_active(
        SlotId::new(1),
        &[NodeId(10)],
        std::slice::from_ref(&scope_a),
    );
    state.register_active(
        SlotId::new(2),
        &[NodeId(20)],
        std::slice::from_ref(&scope_b),
    );

    let disposed = state.dispose_or_reuse_starting_from_index(1);
    assert!(disposed.nodes().is_empty());
    assert!(scope_a.is_active());
    assert!(!scope_b.is_active());
    assert_eq!(state.reusable(), &[NodeId(20)]);
}

#[test]
fn exact_activation_rejects_inactive_slot_scopes() {
    let runtime = TestRuntime::new();
    let scope = RecomposeScope::new_for_test(runtime.handle());
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.register_active(slot, &[NodeId(10)], std::slice::from_ref(&scope));
    state.dispose_or_reuse_starting_from_index(0);

    assert!(!scope.is_active());
    assert!(
        state.activate_exact_slot(slot).is_none(),
        "inactive retained slots must run subcomposition when they return"
    );
    assert_eq!(state.reusable(), vec![NodeId(10)]);
}

#[test]
fn exact_activation_of_active_slot_keeps_scopes_live() {
    let runtime = TestRuntime::new();
    let scope = RecomposeScope::new_for_test(runtime.handle());
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.register_active(slot, &[NodeId(10)], std::slice::from_ref(&scope));

    let activation = state
        .activate_exact_slot(slot)
        .expect("active slots should exact-activate without subcomposition");

    assert_eq!(activation.nodes, &[NodeId(10)]);
    assert!(
        !activation.was_recycled,
        "active slots are already live and must not be treated as recycled"
    );
    assert!(scope.is_active());
    assert!(state.reusable().is_empty());
}

#[test]
fn sequential_active_slots_activate_through_cursor() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(20)], &[]);
    state.register_active(SlotId::new(3), &[NodeId(30)], &[]);

    state.begin_pass();

    assert_eq!(
        state.activate_current_active_slot(SlotId::new(1)),
        Some(&[NodeId(10)][..])
    );
    assert_eq!(state.active_slot_cursor(), 1);
    assert_eq!(
        state.activate_current_active_slot(SlotId::new(2)),
        Some(&[NodeId(20)][..])
    );
    assert_eq!(state.active_slot_cursor(), 2);
    assert_eq!(
        state.activate_current_active_slot(SlotId::new(3)),
        Some(&[NodeId(30)][..])
    );
    assert_eq!(state.active_slot_cursor(), 3);

    assert!(state.finish_pass().nodes().is_empty());
    assert!(state.reusable().is_empty());
}

#[test]
fn recycling_skipped_slot_restores_cursor_exact_activation() {
    let mut state = SubcomposeState::default();
    state.register_active(SlotId::new(0), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(1), &[NodeId(20)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(30)], &[]);

    state.begin_pass();

    assert_eq!(state.activate_current_active_slot(SlotId::new(1)), None);
    assert!(
        state
            .recycle_active_slots_where(|slot_id| slot_id.raw() < 1)
            .nodes()
            .is_empty()
    );

    assert_eq!(
        state.activate_current_active_slot(SlotId::new(1)),
        Some(&[NodeId(20)][..])
    );
    assert_eq!(state.active_slot_cursor(), 1);
}

#[test]
fn recycling_slots_from_the_middle_keeps_the_order_of_the_others() {
    let mut state = SubcomposeState::default();
    for (slot, node) in (0..7).zip(0..) {
        state.register_active(SlotId::new(slot), &[NodeId(node)], &[]);
    }

    state.begin_pass();
    assert!(state.activate_current_active_slot(SlotId::new(0)).is_some());
    let disposed = state.recycle_active_slots_where(|slot| slot.raw() % 3 != 2);
    assert!(disposed.nodes().is_empty());
    assert_eq!(
        state.active_slots(),
        [SlotId::new(0), SlotId::new(2), SlotId::new(5)]
    );
    assert_eq!(state.active_slot_cursor(), 1);
    assert_eq!(
        state.reusable(),
        [NodeId(1), NodeId(3), NodeId(4), NodeId(6)]
    );

    state.register_active(SlotId::new(5), &[NodeId(5)], &[]);
    state.register_active(SlotId::new(9), &[NodeId(9)], &[]);
    assert_eq!(
        state.active_slots(),
        [0, 5, 9, 2].map(SlotId::new),
        "a slot takes the place of the cursor"
    );
    assert_eq!(state.active_slot_cursor(), 3);
}

#[test]
fn current_active_slot_activation_rejects_invalidated_scopes() {
    let runtime = TestRuntime::new();
    let scope = RecomposeScope::new_for_test(runtime.handle());
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.register_active(slot, &[NodeId(10)], std::slice::from_ref(&scope));

    state.begin_pass();
    scope.invalidate();

    assert_eq!(state.activate_current_active_slot(slot), None);
    assert_eq!(state.active_slot_cursor(), 0);
}

#[test]
fn exact_activation_allows_prefetched_recycled_slots() {
    let runtime = TestRuntime::new();
    let scope = RecomposeScope::new_for_test(runtime.handle());
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.register_active(slot, &[NodeId(10)], std::slice::from_ref(&scope));
    state.recycle_prefetched_active_slot(slot);

    assert!(!scope.is_active());
    let activation = state
        .activate_exact_slot(slot)
        .expect("prefetched slots should be exact-reactivated");
    assert_eq!(activation.nodes, &[NodeId(10)]);
    assert!(scope.is_active());
    assert!(
        activation.was_recycled,
        "prefetched recycled slots must be reactivated when used"
    );
    assert!(state.reusable().is_empty());
}

#[test]
fn compatible_reuse_does_not_steal_prefetched_exact_slot() {
    let runtime = TestRuntime::new();
    let scope = RecomposeScope::new_for_test(runtime.handle());
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    let exact_slot = SlotId::new(1);
    let requested_slot = SlotId::new(2);

    state.register_active(exact_slot, &[NodeId(10)], std::slice::from_ref(&scope));
    state.recycle_prefetched_active_slot(exact_slot);

    assert_eq!(
        state.take_node_from_reusables(requested_slot),
        None,
        "generic compatible reuse must not move a prefetched exact-reactivation slot"
    );

    let activation = state
        .activate_exact_slot(exact_slot)
        .expect("prefetched exact slot must still be available");
    assert_eq!(activation.nodes, &[NodeId(10)]);
    assert!(scope.is_active());
}

#[test]
fn draining_inactive_precomposed_returns_nodes() {
    let mut state = SubcomposeState::default();
    state.register_precomposed(SlotId::new(7), NodeId(77));
    state.register_active(SlotId::new(8), &[NodeId(88)], &[]);
    let disposed = state.drain_inactive_precomposed();
    assert_eq!(disposed.nodes(), &[NodeId(77)]);
    assert!(state.precomposed().is_empty());
}

#[test]
fn draining_inactive_precomposed_uses_current_pass_activation() {
    let mut state = SubcomposeState::default();
    state.begin_pass();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    assert!(state.finish_pass().nodes().is_empty());

    state.register_precomposed(SlotId::new(1), NodeId(99));

    state.begin_pass();
    let disposed = state.drain_inactive_precomposed();
    assert_eq!(disposed.nodes(), &[NodeId(99)]);
    assert!(state.precomposed().is_empty());
}

#[test]
fn finish_pass_disposes_inactive_slots() {
    let mut state = SubcomposeState::default();
    state.begin_pass();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    assert!(state.finish_pass().nodes().is_empty());

    state.begin_pass();
    let disposed = state.finish_pass();
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.reusable(), &[NodeId(10)]);
}

#[test]
fn finish_pass_keeps_active_slots() {
    let mut state = SubcomposeState::default();
    state.begin_pass();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(20)], &[]);
    let disposed = state.finish_pass();
    assert!(disposed.nodes().is_empty());
    assert!(state.reusable().is_empty());
}

#[test]
fn restoring_active_slot_cursor_recycles_trailing_prefetch_slots() {
    let mut state = SubcomposeState::default();
    state.begin_pass();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    let visible_cursor = state.active_slot_cursor();

    state.register_active(SlotId::new(2), &[NodeId(20)], &[]);
    state.register_active(SlotId::new(3), &[NodeId(30)], &[]);
    state.restore_active_slot_cursor(visible_cursor);

    let disposed = state.finish_pass();
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.active_slots_count(), 1);
    assert_eq!(state.reusable(), &[NodeId(30), NodeId(20)]);
}

#[test]
fn recycling_active_slot_before_cursor_removes_it_from_rendered_set() {
    let mut state = SubcomposeState::default();
    state.begin_pass();
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.register_active(SlotId::new(2), &[NodeId(20)], &[]);
    state.register_active(SlotId::new(3), &[NodeId(30)], &[]);

    let disposed = state.recycle_active_slot(SlotId::new(2));
    assert!(disposed.nodes().is_empty());
    assert_eq!(state.active_slot_cursor(), 2);
    assert_eq!(state.active_slots_count(), 2);
    assert_eq!(state.reusable(), &[NodeId(20)]);

    assert!(state.finish_pass().nodes().is_empty());
    assert_eq!(state.reusable(), &[NodeId(20)]);
}

fn typed(id: u64, content_type: Option<u64>) -> TypedSlot {
    TypedSlot {
        id: SlotId::new(id),
        content_type,
    }
}

#[test]
fn content_type_policy_allows_cross_slot_reuse() {
    let policy = ContentTypeReusePolicy;

    assert!(policy.are_compatible(typed(10, Some(1)), typed(20, Some(1))));
    assert!(policy.are_compatible(typed(20, Some(1)), typed(10, Some(1))));

    assert!(!policy.are_compatible(typed(10, Some(1)), typed(30, Some(2))));
    assert!(!policy.are_compatible(typed(20, Some(1)), typed(30, Some(2))));
}

#[test]
fn content_type_policy_exact_match_always_wins() {
    let policy = ContentTypeReusePolicy;

    assert!(policy.are_compatible(typed(5, None), typed(5, None)));
    assert!(policy.are_compatible(typed(5, Some(1)), typed(5, None)));
}

#[test]
fn content_type_policy_unregistered_slots_not_compatible() {
    let policy = ContentTypeReusePolicy;

    assert!(!policy.are_compatible(typed(10, Some(1)), typed(99, None)));
    assert!(!policy.are_compatible(typed(99, None), typed(10, Some(1))));
    assert!(policy.are_compatible(typed(88, None), typed(99, None)));
}

#[test]
fn content_type_policy_reuses_untyped_slots_in_subcompose_state() {
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.dispose_or_reuse_starting_from_index(0);

    assert_eq!(
        state.take_node_from_reusables(SlotId::new(2)),
        Some((NodeId(10), true)),
        "an untyped cross-slot reuse rebinds the subtree"
    );
    assert_eq!(state.reusable_count, 0);
}

#[test]
fn cross_slot_reuse_moves_slot_host_and_callback_holder() {
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    let old_slot = SlotId::new(1);
    let new_slot = SlotId::new(2);
    let old_host = state.get_or_create_slots(old_slot);
    let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
    let old_holder = state.callback_holder(old_slot);
    let old_calls = Rc::clone(&calls);
    old_holder.update(move || old_calls.borrow_mut().push("old"));
    let forwarded = old_holder.clone_rc();

    state.register_active(old_slot, &[NodeId(10)], &[]);
    state.dispose_or_reuse_starting_from_index(0);

    assert_eq!(
        state.take_node_from_reusables(new_slot),
        Some((NodeId(10), true))
    );
    let new_host = state.get_or_create_slots(new_slot);
    assert!(Rc::ptr_eq(&old_host, &new_host));

    let new_holder = state.callback_holder(new_slot);
    let new_calls = Rc::clone(&calls);
    new_holder.update(move || new_calls.borrow_mut().push("new"));
    forwarded();

    assert_eq!(calls.borrow().as_slice(), ["new"]);
}

#[test]
fn content_type_reuse_in_subcompose_state() {
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    state.register_content_type(SlotId::new(1), 100);
    state.register_content_type(SlotId::new(3), 100);
    state.register_content_type(SlotId::new(2), 200);

    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);

    state.dispose_or_reuse_starting_from_index(0);
    assert_eq!(state.reusable(), &[NodeId(10)]);

    let reused = state.take_node_from_reusables(SlotId::new(3));
    assert_eq!(
        reused,
        Some((NodeId(10), true)),
        "Should reuse node across slots with same content type, as a rebinding"
    );
}

#[test]
fn typed_reusable_pool_respects_policy_compatibility() {
    let mut state = SubcomposeState::new(Box::new(SameTypeRejectsCrossSlotPolicy));

    state.register_content_type(SlotId::new(1), 100);
    state.register_content_type(SlotId::new(3), 100);
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);
    state.dispose_or_reuse_starting_from_index(0);

    let reused = state.take_node_from_reusables(SlotId::new(3));

    assert_eq!(
        reused, None,
        "same-type pool must not bypass SlotReusePolicy::are_compatible"
    );
    assert_eq!(
        state.reusable(),
        vec![NodeId(10)],
        "incompatible typed candidates must stay reusable for a later compatible slot"
    );
}

#[test]
fn content_type_none_clears_policy() {
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));

    state.register_content_type(SlotId::new(1), 100);
    state.register_active(SlotId::new(1), &[NodeId(10)], &[]);

    assert_eq!(state.get_content_type(SlotId::new(1)), Some(100));

    state.update_content_type(SlotId::new(1), None);

    assert_eq!(state.get_content_type(SlotId::new(1)), None);

    state.dispose_or_reuse_starting_from_index(0);

    state.register_content_type(SlotId::new(2), 100);

    let reused = state.take_node_from_reusables(SlotId::new(2));
    assert_eq!(
        reused, None,
        "Untyped slot should not match typed slot 2 (type 100)"
    );
}

#[test]
fn moving_last_reusable_node_transfers_slot_composition() {
    let mut state = SubcomposeState::new(Box::new(ContentTypeReusePolicy));
    let slot_a = SlotId::new(1);
    let slot_b = SlotId::new(2);

    state.register_content_type(slot_a, 7);
    state.register_content_type(slot_b, 7);
    let host = state.get_or_create_slots(slot_a);
    let _callback = state.callback_holder(slot_a);

    state.register_active(slot_a, &[NodeId(10)], &[]);
    assert!(
        state
            .dispose_or_reuse_starting_from_index(0)
            .nodes()
            .is_empty()
    );
    let slot_a_record = state.slots.get(&slot_a).expect("pooled slot record");
    assert!(slot_a_record.composition.is_some());
    assert!(slot_a_record.callback.is_some());
    assert_eq!(state.get_content_type(slot_a), Some(7));
    assert_eq!(state.reusable_count, 1);

    let reused = state.take_node_from_reusables(slot_b);
    assert_eq!(reused, Some((NodeId(10), true)));
    let transferred_host = state.get_or_create_slots(slot_b);
    assert!(Rc::ptr_eq(&host, &transferred_host));
    assert!(
        !state.slots.contains_key(&slot_a),
        "the slot the node left keeps nothing"
    );
    assert_eq!(state.get_content_type(slot_b), Some(7));
    assert_eq!(state.reusable_count, 0);
}

#[test]
fn reusable_pool_removal_tolerates_missing_slot_count() {
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.pool.push(None, slot, [NodeId(10)]);
    state.reusable_count = 1;

    let removed = state.remove_from_reusable_pools(NodeId(10));

    assert_eq!(removed, Some(slot));
    assert_eq!(state.pool.untyped_len(), 0);
    assert_eq!(state.reusable_count, 0);
}

#[test]
fn typed_reusable_pool_removal_tolerates_missing_slot_count() {
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    state.pool.push(Some(7), slot, [NodeId(10)]);
    state.reusable_count = 1;

    let removed = state.remove_from_reusable_pools(NodeId(10));

    assert_eq!(removed, Some(slot));
    assert_eq!(state.pool.type_count(), 0);
    assert_eq!(state.reusable_count, 0);
}

#[test]
fn a_slot_is_retained_while_active_or_in_the_reuse_pool() {
    let mut pooled = SubcomposeState::default();
    let slot = SlotId::new(1);
    assert!(!pooled.slot_is_retained(slot));
    pooled.register_active(slot, &[NodeId(10)], &[]);
    assert!(pooled.slot_is_retained(slot), "an active slot is retained");
    assert!(
        pooled
            .dispose_or_reuse_starting_from_index(0)
            .nodes()
            .is_empty()
    );
    assert!(
        pooled.slot_is_retained(slot),
        "a slot in the reuse pool can be reactivated"
    );

    let mut unpooled = SubcomposeState::default();
    unpooled.set_reusable_pool_limits(0, 0);
    unpooled.register_active(slot, &[NodeId(10)], &[]);
    assert_eq!(
        unpooled.dispose_or_reuse_starting_from_index(0).nodes(),
        &[NodeId(10)]
    );
    assert!(
        !unpooled.slot_is_retained(slot),
        "a disposed slot is not retained"
    );
}
