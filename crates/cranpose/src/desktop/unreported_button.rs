// The primary button as the platform's pointer shows it ahead of the event
// queue. A press or a release that the pointer shows may still wait in the
// queue, with the place and the moves that led there. The app takes it from
// the pointer only when the queue was read to its end after it showed up.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ButtonChange {
    Press,
    Release,
}

#[derive(Clone, Copy, Debug)]
struct Sighting {
    change: ButtonChange,
    first_turn: u64,
    last_turn: u64,
}

// Turns count the times that the event loop read its queue and looks at the
// platform's pointer.
#[derive(Debug, Default)]
pub(super) struct UnreportedButton {
    turn: u64,
    sighting: Option<Sighting>,
}

impl UnreportedButton {
    pub(super) fn begin_turn(&mut self) {
        let previous = self.turn;
        self.turn += 1;
        self.sighting = self.sighting.filter(|seen| seen.last_turn == previous);
    }

    // Whether no event told of `change`, which the pointer shows in this
    // turn: the pointer showed it in an earlier turn already.
    pub(super) fn is_missed(&mut self, change: ButtonChange) -> bool {
        let first_turn = self
            .sighting
            .filter(|seen| seen.change == change)
            .map_or(self.turn, |seen| seen.first_turn);
        self.sighting = Some(Sighting {
            change,
            first_turn,
            last_turn: self.turn,
        });
        first_turn < self.turn
    }

    // Whether the pointer showed a change first in this turn, so the event
    // loop has to read its queue again before it waits.
    pub(super) fn awaits_an_event(&self) -> bool {
        self.sighting
            .is_some_and(|seen| seen.first_turn == self.turn)
    }
}

#[cfg(test)]
#[path = "tests/unreported_button_tests.rs"]
mod tests;
