use alloc::sync::Arc;

use crate::resource::{BufferAccessResult, BufferMapCallback};

/// Receives the results of one or more buffer map requests.
pub trait BufferMapObserver: Send + Sync {
    /// The buffer now permits mapped access.
    fn mapped(&self);

    /// The request failed or the application canceled it.
    fn failed(&self);
}

pub(crate) enum MapCallback {
    Once(BufferMapCallback),
    Shared(Arc<dyn BufferMapObserver>),
}

impl MapCallback {
    #[inline(never)]
    pub(crate) fn fire(self, status: BufferAccessResult) {
        match self {
            Self::Once(callback) => callback(status),
            Self::Shared(observer) => match status {
                Ok(_) => observer.mapped(),
                Err(_) => observer.failed(),
            },
        }
    }
}
