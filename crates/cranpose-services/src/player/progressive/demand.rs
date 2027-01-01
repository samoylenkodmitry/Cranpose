use std::sync::{Arc, Weak};

use super::{Readers, cursors::most_unsaved};

/// The side of a [`ProgressiveMedia`](super::ProgressiveMedia) that brings the parts.
///
/// One owner has it, usually the queue of requests of the application. It keeps no file open.
/// Dropping it gives the place to the next owner.
pub struct MediaDemand(Weak<Readers>);

/// A part whose length does not fit its place in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a part of the file has {got} bytes in place of {expected}")]
pub struct WrongPartLength {
    /// The bytes of the part in the file.
    pub expected: u64,
    /// The bytes that came.
    pub got: u64,
}

impl MediaDemand {
    pub(super) fn new(readers: &Arc<Readers>) -> Self {
        Self(Arc::downgrade(readers))
    }

    /// Wakes the producer when a reader needs data, downloads change, a save
    /// finishes or the last reader closes. Register before asking for the first
    /// part. Replace or drop this demand to remove the callback. The callback
    /// can run on a reader or cache thread and should only signal the producer.
    pub fn on_change(&mut self, notify: impl Fn() + Send + Sync + 'static) {
        if let Some(readers) = self.0.upgrade() {
            let old = readers
                .changed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .replace(Arc::new(notify));
            drop(old);
        }
    }

    /// Whether a player or a download still has the file and no failure ended it.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|readers| readers.media.lock().failure.is_none())
    }

    /// The bytes of the whole file, or `None` when nobody has it any more.
    #[must_use]
    pub fn size(&self) -> Option<u64> {
        Some(self.0.upgrade()?.media.grid.size)
    }

    /// The number of the next part to bring, without the parts that are `on_the_way`.
    ///
    /// The part that a player needs first comes first. A download gets the rest in the order of
    /// the file.
    #[must_use]
    pub fn next_part(&self, on_the_way: impl Fn(u64) -> bool) -> Option<u64> {
        let readers = self.0.upgrade()?;
        let state = readers.media.lock();
        if state.failure.is_some() || state.stored.is_full() {
            return None;
        }
        let is_missing = |part: u64| !state.has(part) && !on_the_way(part);
        state
            .cursors
            .next_missing(readers.media.grid, is_missing)
            .or_else(|| {
                if state.downloads == 0 || state.fresh.len() >= most_unsaved(readers.media.grid) {
                    return None;
                }
                state.stored.missing().find(|part| is_missing(*part))
            })
    }

    /// Hands over the bytes of a part. The cache writes them on a thread of its own.
    pub fn deliver(&self, part: u64, bytes: Vec<u8>) -> Result<(), WrongPartLength> {
        let Some(readers) = self.0.upgrade() else {
            return Ok(());
        };
        let (expected, got) = (readers.media.grid.len_of(part), bytes.len() as u64);
        if expected != got {
            return Err(WrongPartLength { expected, got });
        }
        readers.media.deliver(part, bytes.into());
        Ok(())
    }

    /// Ends the wait of every reader with `reason`. The parts that are here stay readable.
    pub fn fail(&self, reason: impl Into<String>) {
        if let Some(readers) = self.0.upgrade() {
            readers.media.fail(reason.into());
        }
    }
}

impl Drop for MediaDemand {
    fn drop(&mut self) {
        if let Some(readers) = self.0.upgrade() {
            let old = readers
                .changed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            readers.media.lock().demanded = false;
            drop(old);
        }
    }
}
