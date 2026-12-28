//! Every applied snapshot leaves its written states for a later cleanup of
//! their unread records. A state waits once, however often it is written, and
//! no longer than an open snapshot reads its older records.

use cranpose_core::{
    DefaultScheduler, OwnedMutableState, Runtime, scheduler_ref,
    snapshot_v2::{
        GlobalSnapshot, advance_global_snapshot, allocate_record_id, debug_snapshot_v2_stats,
        take_mutable_snapshot,
    },
};

#[test]
fn a_state_written_by_many_snapshots_waits_for_one_cleanup() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let states: Vec<_> = (0..3)
        .map(|_| OwnedMutableState::with_runtime(0_u32, runtime.handle()))
        .collect();
    let waiting = || debug_snapshot_v2_stats().extra_state_objects_len;
    let reader = GlobalSnapshot::get_or_create().take_nested_snapshot(None);

    for value in 1..=100 {
        let snapshot = take_mutable_snapshot(None, None);
        snapshot.enter(|| {
            for state in &states {
                state.set(value);
            }
        });
        snapshot.apply().check();
    }
    assert_eq!(waiting(), states.len());
    assert_eq!(reader.enter(|| states[0].get()), 0);

    reader.dispose();
    for _ in 0..2 {
        advance_global_snapshot(allocate_record_id());
    }
    assert_eq!(waiting(), 0);
    assert_eq!(states[2].get(), 100);
}
