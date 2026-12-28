// When the event loop asks for the state of the platform's pointer while a
// button is held or the pointer moves. An X server answers with a round trip.
// The loop waits for it between two frames, so it asks only now and then.

use std::time::{Duration, Instant};

// How long a change of the button that no event told of may stay unseen.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Default)]
pub(super) struct PointerLooks {
    next: Option<Instant>,
    // The look that a turn left out, due by then.
    owed: Option<Instant>,
}

impl PointerLooks {
    // Whether a turn at `now` with something to watch looks at the pointer.
    pub(super) fn is_due(&mut self, now: Instant) -> bool {
        self.owed = self.next.filter(|next| now < *next);
        let due = self.owed.is_none();
        if due {
            self.look(now);
        }
        due
    }

    // A look at `now`, due or not.
    pub(super) fn look(&mut self, now: Instant) {
        self.owed = None;
        self.next = Some(now + LOOK_INTERVAL);
    }

    // Ends the watch: nothing is held and nothing moved.
    pub(super) fn rest(&mut self) {
        self.owed = None;
    }

    // When the event loop has to wake for a look that it left out.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.owed
    }
}

#[cfg(test)]
#[path = "tests/pointer_looks_tests.rs"]
mod tests;
