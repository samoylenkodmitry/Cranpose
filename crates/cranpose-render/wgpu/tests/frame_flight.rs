use std::{
    num::NonZeroU32,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::support;

#[test]
fn frame_flight_bound_stays_ready_without_in_flight_presents() {
    let _lock = support::gpu_test_lock();
    let mut renderer = support::headless_renderer_beside_locked().expect("headless GPU renderer");
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_cb = Arc::clone(&wakes);
    renderer.bound_frames_in_flight(NonZeroU32::MIN, move || {
        wakes_cb.fetch_add(1, Ordering::AcqRel);
    });
    assert!(renderer.can_present_frame());
    assert!(!renderer.is_waiting_for_frame_flight());
    renderer.clear_frame_flight_bound();
    assert!(renderer.can_present_frame());
    assert!(!renderer.is_waiting_for_frame_flight());
    assert_eq!(wakes.load(Ordering::Acquire), 0);
}
