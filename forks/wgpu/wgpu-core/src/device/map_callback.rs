use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

use super::BufferMapPendingClosure;
use crate::resource::{BufferAccessResult, BufferMapCallback};

pub(crate) enum MapCallback {
    Once(BufferMapCallback),
    Batch(Arc<AtomicBool>),
}

impl MapCallback {
    // A batch has no application code. Its last reference publishes the
    // result. Only a user callback must wait for the queue to release locks.
    pub(crate) fn complete(self, status: BufferAccessResult) -> Option<BufferMapPendingClosure> {
        match self {
            Self::Once(callback) => Some((Some(callback), status)),
            Self::Batch(failed) => {
                if status.is_err() {
                    failed.store(true, Ordering::Release);
                }
                None
            }
        }
    }
}
