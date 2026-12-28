//! Encoded bytes that an application hands to a player piece by piece.

use std::{fmt, io, sync::Arc, time::Duration};

/// The encoded bytes of a [`MediaItem`](super::MediaItem) that the application brings itself.
///
/// A messenger or a client of a private server has a protocol of its own, so no URI names its
/// files. The player reads such a file by offset and starts before all of it is here. It reads the
/// index of the file first, which can stand at the end, and jumps when the user seeks.
///
/// The player reads on threads of its own. The browser has no such thread, so the player there
/// collects the whole file before it starts.
pub trait MediaByteSource: Send + Sync {
    /// The bytes of the whole file.
    fn size(&self) -> u64;

    /// Copies bytes at `offset` into `out` and returns their number, which is zero at the end.
    ///
    /// The call waits up to `patience` for the first byte and then fails with
    /// [`io::ErrorKind::TimedOut`]. The player asks again unless the user closed the item. Any
    /// other error ends the playback.
    fn read_at(&self, offset: u64, out: &mut [u8], patience: Duration) -> io::Result<usize>;
}

impl<S: MediaByteSource + ?Sized> MediaByteSource for Arc<S> {
    fn size(&self) -> u64 {
        (**self).size()
    }

    fn read_at(&self, offset: u64, out: &mut [u8], patience: Duration) -> io::Result<usize> {
        (**self).read_at(offset, out, patience)
    }
}

/// A shared [`MediaByteSource`]. Two handles are equal when they share one source.
#[derive(Clone)]
pub struct MediaByteSourceRef(Arc<dyn MediaByteSource>);

impl MediaByteSourceRef {
    /// A handle to `source`.
    pub fn new(source: impl MediaByteSource + 'static) -> Self {
        Self(Arc::new(source))
    }
}

impl std::ops::Deref for MediaByteSourceRef {
    type Target = dyn MediaByteSource;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl PartialEq for MediaByteSourceRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for MediaByteSourceRef {}

impl fmt::Debug for MediaByteSourceRef {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("MediaByteSource")
            .field("size", &self.0.size())
            .finish_non_exhaustive()
    }
}
