use std::rc::Rc;

use cranpose_core::{SlotId, SubcomposeState};

#[test]
fn replacing_a_capture_key_releases_the_previous_value_and_matches_only_its_own_type() {
    let mut state = SubcomposeState::default();
    let slot = SlotId::new(1);
    let first = Rc::new(7_u32);
    let previous = Rc::downgrade(&first);
    state.store_retained_capture_key(slot, first);
    assert!(state.retained_capture_key_matches(slot, &Rc::new(7_u32)));

    state.store_retained_capture_key(slot, Rc::new(8_u32));
    assert!(previous.upgrade().is_none());
    assert!(!state.retained_capture_key_matches(slot, &Rc::new(7_u32)));
    assert!(state.retained_capture_key_matches(slot, &Rc::new(8_u32)));

    state.store_retained_capture_key(slot, 8_u32);
    assert!(!state.retained_capture_key_matches(slot, &Rc::new(8_u32)));
    assert!(!state.retained_capture_key_matches(slot, &8_i32));
    assert!(state.retained_capture_key_matches(slot, &8_u32));
}
