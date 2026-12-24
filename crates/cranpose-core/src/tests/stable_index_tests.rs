use super::*;
use crate::collections::id_pages::PAGE_LEN;

#[test]
fn an_unseen_id_has_no_slot_and_generation_zero() {
    let index = StableIndex::default();

    assert_eq!(index.slot(NodeId(7)), None);
    assert_eq!(index.generation(NodeId(7)), 0);
    assert_eq!(index.live(), 0);
    assert_eq!(index.occupied(), 0);
    assert_eq!(index.capacity(), 0);
}

#[test]
fn a_fresh_id_takes_its_slot_at_generation_zero() {
    let mut index = StableIndex::default();
    let slot = DenseSlot::slab(0, 11);

    index.insert_fresh(NodeId(3), slot);

    assert_eq!(index.slot(NodeId(3)), Some(slot));
    assert_eq!(index.generation(NodeId(3)), 0);
    assert_eq!(index.live(), 1);
    assert_eq!(index.occupied(), 1);
    assert!(index.capacity() > 0 && index.capacity() <= PAGE_LEN);
}

#[test]
fn a_fresh_insert_resets_a_generation_left_behind() {
    let mut index = StableIndex::default();
    index.insert_fresh(NodeId(5), DenseSlot::slab(0, 0));
    index.release(NodeId(5));

    index.insert_fresh(NodeId(5), DenseSlot::slab(0, 2));

    assert_eq!(index.generation(NodeId(5)), 0);
}

#[test]
fn releasing_counts_a_generation_and_setting_a_slot_keeps_it() {
    let mut index = StableIndex::default();
    let first = DenseSlot::slab(0, 4);
    let second = DenseSlot::slab(0, 6);
    index.insert_fresh(NodeId(9), first);

    assert_eq!(index.release(NodeId(9)), Some((first, RecycleOrigin::Cold)));
    assert_eq!(index.slot(NodeId(9)), None);
    assert_eq!(index.generation(NodeId(9)), 1);
    assert_eq!(index.live(), 0);
    assert_eq!(
        index.occupied(),
        1,
        "a retired generation stays until pruned"
    );

    assert_eq!(
        index.set_slot(
            NodeId(9),
            second,
            RecycleOrigin::Warm,
            NodeVirtuality::Concrete,
        ),
        1
    );
    assert_eq!(index.slot(NodeId(9)), Some(second));
    assert_eq!(index.generation(NodeId(9)), 1);
    assert_eq!(index.live(), 1);
    assert_eq!(index.occupied(), 1);
}

#[test]
fn releasing_an_unseen_id_starts_its_generation_at_one() {
    let mut index = StableIndex::default();

    assert_eq!(index.release(NodeId(12)), None);

    assert_eq!(index.generation(NodeId(12)), 1);
    assert_eq!(index.occupied(), 1);
}

#[test]
fn retain_retired_forgets_only_generations_without_a_slot_it_does_not_keep() {
    let mut index = StableIndex::default();
    let kept = DenseSlot::slab(0, 0);
    index.insert_fresh(NodeId(1), kept);
    index.insert_fresh(NodeId(2), DenseSlot::slab(0, 1));
    index.insert_fresh(NodeId(3), DenseSlot::slab(0, 2));
    index.release(NodeId(2));
    index.release(NodeId(3));

    index.retain_retired(|id| id == NodeId(3));

    assert_eq!(
        index.slot(NodeId(1)),
        Some(kept),
        "a live id is never pruned"
    );
    assert_eq!(
        index.generation(NodeId(2)),
        0,
        "a dropped id's generation is forgotten"
    );
    assert_eq!(
        index.generation(NodeId(3)),
        1,
        "a kept id's generation stays"
    );
    assert_eq!(index.live(), 1);
    assert_eq!(index.occupied(), 2);
}

#[test]
fn a_page_frees_when_its_last_id_retires_and_is_reused_for_a_new_range() {
    let mut index = StableIndex::default();
    let ids: Vec<NodeId> = (0..PAGE_LEN).map(NodeId).collect();
    for &id in &ids {
        index.insert_fresh(
            id,
            DenseSlot::slab(0, u32::try_from(id.0).expect("page index fits u32")),
        );
    }
    assert!(index.capacity() >= PAGE_LEN);

    for &id in &ids {
        index.release(id);
    }
    index.retain_retired(|_| false);
    assert_eq!(index.capacity(), 0, "an empty index frees its storage");
    assert_eq!(index.occupied(), 0);

    let reused = DenseSlot::slab(0, 0);
    index.insert_fresh(NodeId(PAGE_LEN * 3), reused);
    assert_eq!(index.capacity(), PAGE_LEN);
    assert_eq!(index.slot(NodeId(PAGE_LEN * 3)), Some(reused));
    assert_eq!(
        index.slot(NodeId(0)),
        None,
        "the reused page holds nothing of the old range"
    );
}

#[test]
fn ids_far_apart_share_nothing_and_free_their_directories() {
    let mut index = StableIndex::default();
    let far = 900_000_000;
    let first = DenseSlot::slab(0, 0);
    let second = DenseSlot::slab(0, 1);
    index.insert_fresh(NodeId(1), first);
    index.insert_fresh(NodeId(far), second);

    assert_eq!(index.slot(NodeId(1)), Some(first));
    assert_eq!(index.slot(NodeId(far)), Some(second));
    assert_eq!(index.slot(NodeId(far - 1)), None);
    assert!(index.capacity() <= 2 * PAGE_LEN);

    index.release(NodeId(far));
    index.retain_retired(|_| false);
    assert_eq!(index.slot(NodeId(far)), None);
    assert_eq!(index.generation(NodeId(far)), 0);
    assert!(index.capacity() <= PAGE_LEN);
}

#[test]
fn window_recenters_over_active_ids_after_page_churn_while_root_lives() {
    let mut index = StableIndex::default();
    let root = DenseSlot::slab(0, 0);
    index.insert_fresh(NodeId(0), root);

    for id in 1..3601usize {
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(id).expect("id fits u32")),
        );
    }
    for id in 3601..4369usize {
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(id).expect("id fits u32")),
        );
    }
    for id in 1..3601usize {
        index.release(NodeId(id));
    }
    index.retain_retired(|_| false);

    assert_eq!(index.slot(NodeId(0)), Some(root), "root stays reachable");
    assert_eq!(index.low_slot(NodeId(0)), None, "root moved out to far");
    for id in 3601..4369usize {
        let expected = DenseSlot::slab(0, u32::try_from(id).expect("id fits u32"));
        assert_eq!(
            index.low_slot(NodeId(id)),
            Some(expected),
            "active id {id} stays on the flat low fast path after spill"
        );
    }

    // Touching the old root below `low_base` must not cap future upward growth.
    let new_root = DenseSlot::slab(0, 9999);
    index.set_slot(
        NodeId(0),
        new_root,
        RecycleOrigin::Warm,
        NodeVirtuality::Concrete,
    );
    assert_eq!(index.slot(NodeId(0)), Some(new_root));

    for id in 4369..4500usize {
        let slot = DenseSlot::slab(0, u32::try_from(id).expect("id fits u32"));
        index.insert_fresh(NodeId(id), slot);
        assert_eq!(
            index.low_slot(NodeId(id)),
            Some(slot),
            "fresh sequential id {id} after spill lands in low"
        );
    }
}

#[test]
fn window_promotes_far_cluster_when_new_page_opens_above_sparse_low() {
    let mut index = StableIndex::default();
    let root = DenseSlot::slab(0, 0);
    index.insert_fresh(NodeId(0), root);
    for id in 5000..5100usize {
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(id).expect("id fits u32")),
        );
    }
    assert!(index.far_dominates());
    assert!(index.recenter_low_window());
    assert_eq!(index.slot(NodeId(0)), Some(root));
    for id in 5000..5100usize {
        let expected = DenseSlot::slab(0, u32::try_from(id).expect("id fits u32"));
        assert_eq!(index.low_slot(NodeId(id)), Some(expected));
    }
}

#[test]
fn sparse_far_entries_do_not_retrigger_recenter_and_leave_future_ids_unblocked() {
    let mut index = StableIndex::default();
    for step in 0..80usize {
        let id = step * 1000;
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(step).expect("step fits u32")),
        );
    }
    assert!(index.far_dominates());
    assert!(index.recenter_low_window());
    assert!(!index.far_dominates());
    // Sequential allocations after the highest sparse id land directly in `low`.
    let fresh = DenseSlot::slab(0, 800);
    index.insert_fresh(NodeId(79_001), fresh);
    assert_eq!(index.low_slot(NodeId(79_001)), Some(fresh));
    for step in 0..80usize {
        assert_eq!(
            index.slot(NodeId(step * 1000)),
            Some(DenseSlot::slab(
                0,
                u32::try_from(step).expect("step fits u32")
            ))
        );
    }
}
#[test]
fn sequential_fresh_append_respects_retired_tail_and_far_cap_limit() {
    let mut index = StableIndex::default();
    for id in 0..64usize {
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(id).expect("id fits u32")),
        );
    }

    // Same-frame removal leaves the retired generation in `low`; re-inserting
    // that sequential id takes the in-bounds path and preserves counts.
    assert!(index.release(NodeId(63)).is_some());
    assert_eq!(index.generation(NodeId(63)), 1);
    assert_eq!(
        index.set_slot(
            NodeId(63),
            DenseSlot::slab(0, 163),
            RecycleOrigin::Warm,
            NodeVirtuality::Concrete,
        ),
        1
    );
    assert_eq!(index.live(), 64);
    assert_eq!(index.occupied(), 64);

    // Pruning the tail pops `low.len()` below `low.capacity()`; a fresh insert
    // at that exact sequential id appends cleanly at generation 0.
    for id in 32..64usize {
        assert!(index.release(NodeId(id)).is_some());
    }
    index.retain_retired(|_| false);
    assert_eq!(index.low_len(), 32);
    assert!(index.low_capacity() >= 64);
    let back = DenseSlot::slab(0, 200);
    index.insert_fresh(NodeId(32), back);
    assert_eq!(index.low_slot(NodeId(32)), Some(back));
    assert_eq!(index.generation(NodeId(32)), 0);
    assert_eq!(index.live(), 33);
    assert_eq!(index.occupied(), 33);

    // An outlier in `far` caps `low_cap_limit`; sequential growth reaching that
    // id must update `far` instead of creating a duplicate slot in `low`.
    let far_id = NodeId(4096);
    let far_slot = DenseSlot::slab(0, 4096);
    index.insert_fresh(far_id, far_slot);
    assert_eq!(index.low_slot(far_id), None);
    assert_eq!(index.slot(far_id), Some(far_slot));

    for id in 33..4096usize {
        index.insert_fresh(
            NodeId(id),
            DenseSlot::slab(0, u32::try_from(id).expect("id fits u32")),
        );
    }
    let replaced_far = DenseSlot::slab(0, 5000);
    index.insert_fresh(far_id, replaced_far);
    assert_eq!(index.low_slot(far_id), None);
    assert_eq!(index.slot(far_id), Some(replaced_far));
    assert_eq!(index.live(), 4097);
    assert_eq!(index.occupied(), 4097);
}

#[test]
fn release_saturates_at_gen_mask_and_disallows_reuse_without_wrapping_to_zero() {
    let mut index = StableIndex::default();
    let id = NodeId(4);
    let slot = DenseSlot::slab(0, 0);
    index.insert_fresh(id, slot);
    // Advance to the last reusable generation (GEN_MASK - 1), then release to GEN_MASK.
    index.update(id, |entry| {
        entry.meta = GEN_MASK - 1;
    });
    assert!(index.release(id).is_some());
    assert_eq!(index.generation(id), GEN_MASK);
    assert!(
        !index.can_reuse_retired(id),
        "exhausted generation must not allow reuse"
    );

    // Releasing an exhausted id must saturate rather than wrap back to 0.
    assert!(index.release(id).is_none());
    assert_eq!(index.generation(id), GEN_MASK);
    assert!(!index.can_reuse_retired(id));
}
