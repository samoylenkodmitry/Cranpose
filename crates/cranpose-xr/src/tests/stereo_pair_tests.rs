use super::*;

#[test]
fn pairs_frames_regardless_of_eye_arrival_order() {
    let mut pair = StereoPair::default();
    let (matched, evicted) = pair.push(EyeSide::Left, 10, "L10");
    assert!(matched.is_none());
    assert_eq!(evicted, 0);

    let (matched, evicted) = pair.push(EyeSide::Right, 10, "R10");
    let matched = matched.expect("pair for frame 10");
    assert_eq!(evicted, 0);
    assert_eq!(matched.metadata, 10);
    assert_eq!(matched.frames, ["L10", "R10"]);
    assert_eq!(matched.dropped, 0);

    // Reverse arrival order: right arrives before left.
    assert!(pair.push(EyeSide::Right, 11, "R11").0.is_none());
    let matched = pair
        .push(EyeSide::Left, 11, "L11")
        .0
        .expect("pair for frame 11");
    assert_eq!(matched.frames, ["L11", "R11"]);
    assert_eq!(matched.dropped, 0);
}

#[test]
fn matching_a_newer_frame_drops_stale_orphans_on_both_sides() {
    let mut pair = StereoPair::default();
    assert!(pair.push(EyeSide::Left, 1, "L1").0.is_none());
    assert!(pair.push(EyeSide::Right, 2, "R2").0.is_none());
    assert!(pair.push(EyeSide::Left, 3, "L3").0.is_none());

    let matched = pair
        .push(EyeSide::Right, 3, "R3")
        .0
        .expect("pair for frame 3");
    assert_eq!(matched.frames, ["L3", "R3"]);
    // R2 (before R3 in right queue) and L1 (older than 3 in left queue) were both discarded.
    assert_eq!(matched.dropped, 2);
    assert_eq!(pair.clear(), 0);
}

#[test]
fn pending_queue_is_bounded_when_one_eye_stalls() {
    let mut pair = StereoPair::default();
    let mut evicted_total = 0;
    for key in 0..8 {
        let (matched, evicted) = pair.push(EyeSide::Left, key, key);
        assert!(matched.is_none());
        evicted_total += evicted;
    }
    assert_eq!(evicted_total, 4);
    assert_eq!(pair.clear(), 4);
}
