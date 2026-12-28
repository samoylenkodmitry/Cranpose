use super::*;
use crate::tests::state_mock::MockState;

fn add(set: &mut SnapshotWeakSet, state: &Rc<MockState>) {
    let object: Rc<dyn StateObject> = Rc::<MockState>::clone(state);
    set.add(&object);
}

#[test]
fn test_weak_set_new() {
    let set = SnapshotWeakSet::new();
    assert!(set.is_empty());
    assert_eq!(set.len(), 0);
}

#[test]
fn test_weak_set_add_single() {
    let mut set = SnapshotWeakSet::new();
    let state = MockState::tracked(42);

    add(&mut set, &state);
    assert_eq!(set.len(), 1);
    assert_eq!(set.alive_count(), 1);
}

#[test]
fn test_weak_set_add_multiple() {
    let mut set = SnapshotWeakSet::new();
    let state1 = MockState::tracked(1);
    let state2 = MockState::tracked(2);
    let state3 = MockState::tracked(3);

    add(&mut set, &state1);
    add(&mut set, &state2);
    add(&mut set, &state3);

    assert_eq!(set.len(), 3);
    assert_eq!(set.alive_count(), 3);
}

#[test]
fn test_weak_set_removes_dead_references() {
    let mut set = SnapshotWeakSet::new();

    {
        let state1 = MockState::tracked(1);
        let state2 = MockState::tracked(2);
        add(&mut set, &state1);
        add(&mut set, &state2);
        assert_eq!(set.alive_count(), 2);
    }

    assert_eq!(set.len(), 2);
    assert_eq!(set.alive_count(), 0);

    set.remove_if(|_| true);
    assert_eq!(set.len(), 0);
    assert!(set.is_empty());
}

#[test]
fn test_weak_set_remove_if_predicate() {
    let mut set = SnapshotWeakSet::new();
    let state1 = MockState::tracked(1);
    let state2 = MockState::tracked(2);
    let state3 = MockState::tracked(3);

    add(&mut set, &state1);
    add(&mut set, &state2);
    add(&mut set, &state3);

    set.remove_if(|state: &dyn StateObject| {
        let mock = state.as_any().downcast_ref::<MockState>().unwrap();
        mock.value() % 2 != 0
    });

    assert_eq!(set.alive_count(), 2);
}

#[test]
fn test_weak_set_mixed_alive_and_dead() {
    let mut set = SnapshotWeakSet::new();
    let state1 = MockState::tracked(1);

    add(&mut set, &state1);

    {
        let state2 = MockState::tracked(2);
        add(&mut set, &state2);
    }

    let state3 = MockState::tracked(3);
    add(&mut set, &state3);

    assert_eq!(set.len(), 3);
    assert_eq!(set.alive_count(), 2);

    set.remove_if(|_| true);
    assert_eq!(set.len(), 2);
    assert_eq!(set.alive_count(), 2);
}

#[test]
fn test_weak_set_remove_if_keeps_matching() {
    let mut set = SnapshotWeakSet::new();
    let state1 = MockState::tracked(10);
    let state2 = MockState::tracked(20);
    let state3 = MockState::tracked(30);

    add(&mut set, &state1);
    add(&mut set, &state2);
    add(&mut set, &state3);

    set.remove_if(|state: &dyn StateObject| {
        let mock = state.as_any().downcast_ref::<MockState>().unwrap();
        mock.value() >= 20
    });

    assert_eq!(set.alive_count(), 2);
}

#[test]
fn test_weak_set_remove_all() {
    let mut set = SnapshotWeakSet::new();
    let states: Vec<_> = (0..5).map(MockState::tracked).collect();

    for state in &states {
        add(&mut set, &state);
    }

    assert_eq!(set.alive_count(), 5);

    set.remove_if(|_| false);
    assert!(set.is_empty());
    assert_eq!(set.alive_count(), 0);
}

#[test]
fn test_weak_set_holds_a_state_once_until_a_cleanup_lets_it_go() {
    let mut set = SnapshotWeakSet::new();
    let state = MockState::tracked(1);

    add(&mut set, &state);
    add(&mut set, &state);
    set.remove_if(|_| true);
    add(&mut set, &state);
    assert_eq!(set.len(), 1);

    set.remove_if(|_| false);
    add(&mut set, &state);
    assert_eq!(set.len(), 1);
}

#[test]
fn test_weak_set_takes_a_state_that_a_dropped_set_held() {
    let state = MockState::tracked(1);
    add(&mut SnapshotWeakSet::new(), &state);

    let mut set = SnapshotWeakSet::new();
    add(&mut set, &state);
    assert_eq!(set.len(), 1);
}
