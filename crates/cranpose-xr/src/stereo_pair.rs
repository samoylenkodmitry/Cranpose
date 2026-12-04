//! Pairs left and right decoded eye frames by their shared metadata key.
//!
//! Two decoders running in parallel can emit the two eyes of a frame in either order, and a
//! dropped packet or refused frame on one eye can leave an orphan behind. Keeping a small bounded
//! queue per eye pairs matching frames as soon as both arrive and discards stale orphans so neither
//! decoder stalls.

use std::collections::VecDeque;

// Maximum pending unmatched frames kept per eye before evicting the oldest.
const MAX_PENDING: usize = 4;

// Which eye a decoded frame belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EyeSide {
    Left,
    Right,
}

// A matched pair of frames for one metadata key, along with how many stale or evicted single-eye
// frames were dropped while producing it.
pub(crate) struct Paired<T> {
    pub(crate) metadata: u64,
    pub(crate) frames: [T; 2],
    pub(crate) dropped: u64,
}

// Holds unmatched per-eye frames until the opposite eye arrives with the same metadata key.
pub(crate) struct StereoPair<T> {
    left: VecDeque<(u64, T)>,
    right: VecDeque<(u64, T)>,
}

impl<T> Default for StereoPair<T> {
    fn default() -> Self {
        Self {
            left: VecDeque::new(),
            right: VecDeque::new(),
        }
    }
}

impl<T> StereoPair<T> {
    // Inserts one eye's frame under `metadata`. Returns a matched `[left, right]` pair when the
    // opposite eye already waits with the same key, or `(None, evicted)` when it waits.
    pub(crate) fn push(
        &mut self,
        side: EyeSide,
        metadata: u64,
        frame: T,
    ) -> (Option<Paired<T>>, u64) {
        let (own, other) = match side {
            EyeSide::Left => (&mut self.left, &mut self.right),
            EyeSide::Right => (&mut self.right, &mut self.left),
        };
        if let Some(pos) = other.iter().position(|(key, _)| *key == metadata) {
            let mut dropped = pos as u64;
            other.drain(..pos);
            let (_, partner) = other.pop_front().expect("position found in queue");
            // Discard older unmatched frames from our own side so the stream never goes backward.
            let stale = own.iter().take_while(|(key, _)| *key <= metadata).count();
            own.drain(..stale);
            dropped += stale as u64;
            let frames = match side {
                EyeSide::Left => [frame, partner],
                EyeSide::Right => [partner, frame],
            };
            return (
                Some(Paired {
                    metadata,
                    frames,
                    dropped,
                }),
                0,
            );
        }
        let mut evicted = 0;
        if own.len() >= MAX_PENDING && own.pop_front().is_some() {
            evicted = 1;
        }
        own.push_back((metadata, frame));
        (None, evicted)
    }

    // Drops every waiting unmatched frame and returns how many were discarded.
    pub(crate) fn clear(&mut self) -> u64 {
        let dropped = (self.left.len() + self.right.len()) as u64;
        self.left.clear();
        self.right.clear();
        dropped
    }
}

#[cfg(test)]
#[path = "tests/stereo_pair_tests.rs"]
mod tests;
