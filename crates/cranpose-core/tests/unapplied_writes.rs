//! What a mutable snapshot wrote reaches the state around it through an apply
//! alone, and a nested snapshot's writes stand between its parent's.

use std::panic::{AssertUnwindSafe, catch_unwind};

use cranpose_core::{
    DefaultScheduler, MutableState, OwnedMutableState, Runtime, derivedStateOf,
    ownedMutableStateOf, run_in_mutable_snapshot, scheduler_ref,
    snapshot_v2::{
        GlobalSnapshot, SnapshotApplyResult, advance_global_snapshot, allocate_record_id,
        take_mutable_snapshot,
    },
};

fn with_state(test: impl FnOnce(MutableState<u32>, MutableState<u32>)) {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0u32, runtime.handle());
    let other = OwnedMutableState::with_runtime(0u32, runtime.handle());
    test(state.handle(), other.handle());
}

/// Moves the global state on, which shows it what closed snapshots left.
fn write_elsewhere(other: MutableState<u32>) {
    other.set(other.get() + 1);
    run_in_mutable_snapshot(|| other.set(other.get() + 1)).expect("nothing conflicts");
}

#[test]
fn a_disposed_snapshot_takes_its_writes_along() {
    with_state(|state, other| {
        state.set(1);
        let snapshot = take_mutable_snapshot(None, None);
        snapshot.enter(|| {
            state.set(2);
            state.set(3);
        });
        snapshot.dispose();
        assert_eq!(state.get(), 1);
        write_elsewhere(other);
        assert_eq!(state.get(), 1);
        state.set(4);
        assert_eq!(state.get(), 4);
    });
}

#[test]
fn a_disposed_nested_snapshot_leaves_its_parents_writes() {
    with_state(|state, other| {
        let parent = take_mutable_snapshot(None, None);
        parent.enter(|| {
            state.set(1);
            let nested = take_mutable_snapshot(None, None);
            nested.enter(|| state.set(2));
            nested.dispose();
            assert_eq!(state.get(), 1);
        });
        assert!(matches!(parent.apply(), SnapshotApplyResult::Success));
        assert_eq!(state.get(), 1);
        write_elsewhere(other);
        assert_eq!(state.get(), 1);
    });
}

#[test]
fn a_disposed_parent_takes_the_writes_of_its_applied_children_along() {
    with_state(|state, other| {
        state.set(1);
        let parent = take_mutable_snapshot(None, None);
        parent.enter(|| {
            run_in_mutable_snapshot(|| state.set(2)).expect("the parent wrote nothing");
            assert_eq!(state.get(), 2);
        });
        parent.dispose();
        write_elsewhere(other);
        assert_eq!(state.get(), 1);
    });
}

#[test]
fn a_nested_snapshot_writes_between_two_writes_of_its_parent() {
    with_state(|state, _| {
        run_in_mutable_snapshot(|| {
            state.set(1);
            run_in_mutable_snapshot(|| state.set(state.get() + 1))
                .expect("the nested snapshot saw the parent's write");
            assert_eq!(state.get(), 2);
            state.set(state.get() + 1);
            assert_eq!(state.get(), 3);
        })
        .expect("nothing else wrote");
        assert_eq!(state.get(), 3);
    });
}

#[test]
fn a_parent_writes_over_what_its_applied_child_wrote() {
    with_state(|state, _| {
        run_in_mutable_snapshot(|| {
            run_in_mutable_snapshot(|| state.set(1)).expect("the parent wrote nothing");
            state.set(2);
            assert_eq!(state.get(), 2);
        })
        .expect("nothing else wrote");
        assert_eq!(state.get(), 2);
    });
}

#[test]
fn the_loser_of_a_conflict_leaves_nothing() {
    with_state(|state, other| {
        let first = take_mutable_snapshot(None, None);
        let second = take_mutable_snapshot(None, None);
        first.enter(|| state.set(1));
        second.enter(|| state.set(2));
        assert!(matches!(first.apply(), SnapshotApplyResult::Success));
        assert!(matches!(second.apply(), SnapshotApplyResult::Failure));
        second.dispose();
        write_elsewhere(other);
        assert_eq!(state.get(), 1);
    });
}

#[test]
fn a_handler_that_panics_writes_nothing() {
    with_state(|state, other| {
        state.set(1);
        let result = catch_unwind(AssertUnwindSafe(|| {
            run_in_mutable_snapshot(|| {
                state.set(2);
                panic!("the handler fails after its write");
            })
        }));
        assert!(result.is_err());
        assert_eq!(state.get(), 1);
        write_elsewhere(other);
        assert_eq!(state.get(), 1);
    });
}

#[test]
fn a_snapshot_nested_twice_writes_to_the_one_around_it() {
    with_state(|state, other| {
        let outer = take_mutable_snapshot(None, None);
        outer.enter(|| {
            let middle = take_mutable_snapshot(None, None);
            middle.enter(|| {
                run_in_mutable_snapshot(|| state.set(1)).expect("nobody else wrote");
                assert_eq!(state.get(), 1);
            });
            assert_eq!(state.get(), 0, "the middle one has not applied");
            middle.dispose();
            assert_eq!(state.get(), 0);
            run_in_mutable_snapshot(|| {
                run_in_mutable_snapshot(|| state.set(2)).expect("nobody else wrote");
            })
            .expect("nobody else wrote");
            assert_eq!(state.get(), 2);
        });
        assert!(matches!(outer.apply(), SnapshotApplyResult::Success));
        write_elsewhere(other);
        assert_eq!(state.get(), 2);
    });
}

#[test]
fn nobody_outside_sees_an_applied_child_before_its_parent_applies() {
    with_state(|state, _| {
        let parent = take_mutable_snapshot(None, None);
        parent.enter(|| run_in_mutable_snapshot(|| state.set(1)).expect("nobody else wrote"));
        assert_eq!(state.get(), 0);
        let beside = take_mutable_snapshot(None, None);
        assert_eq!(beside.enter(|| state.get()), 0);
        assert!(matches!(parent.apply(), SnapshotApplyResult::Success));
        assert_eq!(beside.enter(|| state.get()), 0);
        assert_eq!(state.get(), 1);
        beside.dispose();
    });
}

#[test]
fn a_nested_snapshot_and_its_parent_hide_their_later_writes_from_each_other() {
    with_state(|state, other| {
        let parent = take_mutable_snapshot(None, None);
        parent.enter(|| {
            state.set(1);
            let nested = take_mutable_snapshot(None, None);
            state.set(2);
            assert_eq!(nested.enter(|| state.get()), 1);
            nested.enter(|| {
                state.set(3);
                other.set(4);
            });
            assert_eq!((state.get(), other.get()), (2, 0));
            assert!(
                matches!(nested.apply(), SnapshotApplyResult::Failure),
                "both wrote the state, each unseen by the other"
            );
            nested.dispose();
            assert_eq!((state.get(), other.get()), (2, 0));
        });
        assert!(matches!(parent.apply(), SnapshotApplyResult::Success));
        assert_eq!((state.get(), other.get()), (2, 0));
    });
}

#[test]
fn equal_writes_of_a_nested_snapshot_and_its_parent_agree() {
    with_state(|_, _| {
        let state = ownedMutableStateOf(0);
        run_in_mutable_snapshot(|| {
            let nested = take_mutable_snapshot(None, None);
            state.set(5);
            nested.enter(|| state.set(5));
            assert!(matches!(nested.apply(), SnapshotApplyResult::Success));
            assert_eq!(state.get(), 5);
        })
        .expect("nobody else wrote");
        assert_eq!(state.get(), 5);
    });
}

/// Runs `write` while an open snapshot holds the older records, then frees
/// the records that nobody reads any more.
fn clean_up_after(write: impl FnOnce()) {
    let reader = GlobalSnapshot::get_or_create().take_nested_snapshot(None);
    write();
    reader.dispose();
    for _ in 0..2 {
        advance_global_snapshot(allocate_record_id());
    }
}

#[test]
fn a_cleanup_keeps_the_value_that_a_dropped_write_hid() {
    with_state(|state, _| {
        clean_up_after(|| {
            run_in_mutable_snapshot(|| state.set(1)).expect("nobody else wrote");
            let dropped = take_mutable_snapshot(None, None);
            dropped.enter(|| state.set(2));
            dropped.dispose();
        });
        assert_eq!(state.get(), 1);
        state.set(3);
        assert_eq!(state.get(), 3);
    });
}

#[test]
fn a_cleanup_keeps_a_value_that_two_snapshots_wrote_alike() {
    with_state(|_, _| {
        let state = ownedMutableStateOf(0);
        clean_up_after(|| {
            let first = take_mutable_snapshot(None, None);
            let second = take_mutable_snapshot(None, None);
            first.enter(|| state.set(5));
            second.enter(|| state.set(5));
            first.apply().check();
            second.apply().check();
        });
        assert_eq!(state.get(), 5);
        state.set(6);
        assert_eq!(state.get(), 6);
    });
}

#[test]
fn a_handler_reads_a_nested_write_past_what_it_read_before() {
    with_state(|state, _| {
        run_in_mutable_snapshot(|| {
            let nested = take_mutable_snapshot(None, None);
            assert_eq!(state.get(), 0);
            nested.enter(|| state.set(1));
            assert_eq!(state.get(), 0);
            nested.apply().check();
            assert_eq!(state.get(), 1);
        })
        .expect("nobody else wrote");
        assert_eq!(state.get(), 1);
    });
}
