/// An even number of batches, so the last one that takes a turn is a copy.
const TURNS: u8 = 8;

/// The batches of buffer writes that a context got so far. The writes between two
/// submits that draw are one batch.
///
/// A Mali-G76 (driver r18p0, Chrome on a Mate 20 X) shows what the second
/// `bufferSubData` of a context puts over the bytes of the first in the draws before it,
/// when one of the two frames is heavy. A copy over those bytes does no harm, and neither
/// do later writes. The first write that counts is the first one that a draw reads, which
/// the queue does not know. So the first batches take turns: behind each one that
/// `bufferSubData` wrote comes one of copies.
#[derive(Debug, Default)]
pub(super) struct FirstWrites {
    batch: u8,
    drawn: bool,
}

impl FirstWrites {
    pub(super) fn note_draws(&mut self) {
        self.drawn = true;
    }

    /// Whether the write that comes now has to be a copy.
    pub(super) fn next_is_copy(&mut self) -> bool {
        if core::mem::take(&mut self.drawn) {
            self.batch = (self.batch + 1).min(TURNS);
        }
        self.batch % 2 == 1
    }
}
