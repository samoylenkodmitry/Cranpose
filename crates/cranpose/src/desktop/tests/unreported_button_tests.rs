use super::{ButtonChange, UnreportedButton};

#[test]
fn a_change_counts_as_missed_once_the_queue_was_read_after_it_showed_up() {
    let mut button = UnreportedButton::default();
    button.begin_turn();
    assert!(!button.is_missed(ButtonChange::Press));
    assert!(button.awaits_an_event(), "the queue is read once more");
    button.begin_turn();
    assert!(button.is_missed(ButtonChange::Press));
    assert!(
        !button.awaits_an_event(),
        "a press that nothing takes keeps no loop awake"
    );
}

#[test]
fn a_change_that_an_event_told_of_starts_anew_the_next_time() {
    let mut button = UnreportedButton::default();
    button.begin_turn();
    assert!(!button.is_missed(ButtonChange::Press));
    // The event came: nobody asks in the turns that follow.
    button.begin_turn();
    button.begin_turn();
    assert!(!button.is_missed(ButtonChange::Press));
}
