use alloc::{sync::Arc, vec::Vec};
use core::slice::Iter;

/// A tracker that holds strong references to resources.
///
/// This is only used to keep resources alive. Its list starts with `ROOM`
/// places (Cranpose fork).
#[derive(Debug)]
pub(crate) struct StatelessTracker<T, const ROOM: usize = 4> {
    resources: Vec<Arc<T>>,
}

/// The tracker of a kind of resource that a frame's encoder uses many of: its
/// list does not grow over smaller blocks (Cranpose fork).
pub(crate) type FrameTracker<T> = StatelessTracker<T, 16>;

impl<T, const ROOM: usize> StatelessTracker<T, ROOM> {
    pub fn new() -> Self {
        Self {
            resources: Vec::new(),
        }
    }

    /// Inserts a single resource into the resource tracker.
    ///
    /// Returns a reference to the newly inserted resource.
    /// (This allows avoiding a clone/reference count increase in many cases.)
    pub fn insert_single(&mut self, resource: Arc<T>) -> &Arc<T> {
        if self.resources.len() == self.resources.capacity() {
            self.make_room();
        }
        self.resources.push(resource);
        unsafe { self.resources.last().unwrap_unchecked() }
    }

    // Shadow passes cycle through eight groups. A bounded search keeps
    // the cost linear even if every draw introduces a different group.
    #[inline(never)]
    pub(crate) fn track_recent(&mut self, resource: &Arc<T>) {
        let mut recent = self.resources.as_slice();
        let start = recent.len().saturating_sub(8);
        while recent.len() > start {
            let Some((kept, rest)) = recent.split_last() else {
                break;
            };
            if Arc::ptr_eq(kept, resource) {
                return;
            }
            recent = rest;
        }
        self.insert_single(resource.clone());
    }

    #[cold]
    #[inline(never)]
    fn make_room(&mut self) {
        self.resources.reserve(ROOM);
    }
}

impl<'a, T, const ROOM: usize> IntoIterator for &'a StatelessTracker<T, ROOM> {
    type Item = &'a Arc<T>;
    type IntoIter = Iter<'a, Arc<T>>;

    fn into_iter(self) -> Self::IntoIter {
        self.resources.iter()
    }
}
