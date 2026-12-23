//! Who read the layout that a measure left. The layout of a scrolling list
//! changes on each frame, so its write costs nothing while nobody reads it.

use std::cell::Cell;

use cranpose_core::MutableState;

/// The readers of a layout that each measure replaces.
///
/// The layout itself stays in the plain cell that the measure fills. A
/// composable or a draw that calls [`Self::observe`] beside its read runs
/// again once a later layout differs.
pub struct LayoutReaders {
    changes: MutableState<()>,
    // Whether someone read the layout since `changes` was written last.
    read: Cell<bool>,
}

impl LayoutReaders {
    /// Readers for a layout that nobody read yet. The state that wakes them
    /// belongs to the `remember` that runs now, as one of
    /// [`cranpose_core::mutableStateOf`] does.
    pub fn new() -> Self {
        Self {
            changes: cranpose_core::mutableStateOfNeverEqual(()),
            read: Cell::new(false),
        }
    }

    /// Subscribes the scope or the draw that reads the layout now.
    pub fn observe(&self) {
        if self.changes.try_value_subscribed().is_some() {
            self.read.set(true);
        }
    }

    /// Whether a change of the layout has a reader to tell.
    pub fn is_read(&self) -> bool {
        self.read.get()
    }

    /// The state to write once the layout changed, which wakes each reader
    /// once: `None` without readers. The caller writes it when it holds no
    /// borrow of the layout.
    pub fn take_change(&self) -> Option<MutableState<()>> {
        self.read.replace(false).then_some(self.changes)
    }
}

impl Default for LayoutReaders {
    fn default() -> Self {
        Self::new()
    }
}
