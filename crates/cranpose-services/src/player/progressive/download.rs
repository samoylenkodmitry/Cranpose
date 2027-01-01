use super::ProgressiveMedia;

/// A request for the whole of a [`ProgressiveMedia`]. Dropping it pauses the work.
#[derive(Debug)]
pub struct MediaDownload(ProgressiveMedia);

impl MediaDownload {
    pub(super) fn start(media: ProgressiveMedia) -> Self {
        let shared = media.shared();
        let mut state = shared.lock();
        state.downloads += 1;
        // The parts that a full cache refused get their place now.
        let refused: Vec<u64> = if std::mem::replace(&mut state.saving, true) {
            Vec::new()
        } else {
            state.fresh.keys().copied().collect()
        };
        drop(state);
        for part in refused {
            shared.cache.save(shared, part);
        }
        media.0.changed.notify();
        Self(media)
    }

    /// The file that arrives.
    #[must_use]
    pub fn media(&self) -> &ProgressiveMedia {
        &self.0
    }
}

impl Drop for MediaDownload {
    fn drop(&mut self) {
        self.0.shared().lock().downloads -= 1;
        self.0.0.changed.notify();
    }
}
