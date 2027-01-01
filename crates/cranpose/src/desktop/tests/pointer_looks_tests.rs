use std::time::{Duration, Instant};

use super::{LOOK_INTERVAL, PointerLooks};

#[test]
fn a_look_that_a_turn_leaves_out_wakes_the_loop() {
    let mut looks = PointerLooks::default();
    let start = Instant::now();
    assert!(looks.is_due(start));
    assert_eq!(looks.deadline(), None, "a still press keeps no loop awake");
    assert!(!looks.is_due(start + Duration::from_millis(5)));
    assert_eq!(looks.deadline(), Some(start + LOOK_INTERVAL));
    assert!(looks.is_due(start + LOOK_INTERVAL));
    assert_eq!(looks.deadline(), None);
}

#[test]
fn a_look_out_of_turn_puts_off_the_next_one() {
    let mut looks = PointerLooks::default();
    let start = Instant::now();
    assert!(looks.is_due(start));
    let early = start + Duration::from_millis(40);
    looks.look(early);
    assert!(!looks.is_due(start + LOOK_INTERVAL));
    assert_eq!(looks.deadline(), Some(early + LOOK_INTERVAL));
}

#[test]
fn the_end_of_the_press_ends_the_wake() {
    let mut looks = PointerLooks::default();
    let start = Instant::now();
    assert!(looks.is_due(start));
    assert!(!looks.is_due(start + Duration::from_millis(5)));
    looks.rest();
    assert_eq!(looks.deadline(), None);
}
