use std::{
    cell::{Cell, RefCell},
    num::NonZeroU64,
    rc::Rc,
};

use super::{ReadObserver, WriteObserver, allocate_snapshot, close_snapshots_of};
use crate::{
    collections::map::{HashMap, HashSet},
    snapshot_id_set::{SnapshotId, SnapshotIdSet},
    snapshot_pinning::{self, PinHandle},
    state::{ObjectId, RetiredValuesScope, StateObject},
};

// Called once with the state of the snapshot that is being disposed.
type OnDispose = Box<dyn FnOnce(&SnapshotState)>;

// Stands for one write in a snapshot that the global state does not show yet.
// Each write of a thread has its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WriteStamp(NonZeroU64);

impl WriteStamp {
    fn next() -> Option<Self> {
        crate::thread_state::try_snapshots(|state| {
            let stamp = state.last_write_stamp.get() + 1;
            state.last_write_stamp.set(stamp);
            NonZeroU64::new(stamp).map(Self)
        })
        .flatten()
    }
}

pub(crate) struct SnapshotState {
    pub(crate) id: Cell<SnapshotId>,
    // The ids under which this snapshot wrote before its present one, and
    // those of the nested snapshots applied to it.
    previous_ids: RefCell<SnapshotIdSet>,
    pub(crate) invalid: RefCell<SnapshotIdSet>,
    pub(crate) pin_handle: Cell<PinHandle>,
    pub(crate) disposed: Cell<bool>,
    pub(crate) read_observer: RefCell<Option<ReadObserver>>,
    pub(crate) write_observer: RefCell<Option<WriteObserver>>,
    #[expect(clippy::type_complexity, reason = "modified states by id")]
    pub(crate) modified: RefCell<HashMap<ObjectId, (Rc<dyn StateObject>, SnapshotId)>>,
    // The last write that this snapshot sees and the global one does not: its
    // own or one of the snapshot it was taken from.
    last_write: Cell<Option<WriteStamp>>,
    on_dispose: Cell<Option<OnDispose>>,
    runtime_tracking: RuntimeTracking,
    pending_children: RefCell<HashSet<SnapshotId>>,
}

// Whether the runtime counts a snapshot as open, so that disposing it closes
// it there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeTracking {
    Tracked,
    Untracked,
}

// Whether a snapshot pins the records it reads until it is disposed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pinning {
    Pinned,
    Unpinned,
}

impl SnapshotState {
    pub(crate) fn new(
        id: SnapshotId,
        invalid: SnapshotIdSet,
        read_observer: Option<ReadObserver>,
        write_observer: Option<WriteObserver>,
        runtime_tracking: RuntimeTracking,
    ) -> Self {
        Self::new_with_pinning(
            id,
            invalid,
            read_observer,
            write_observer,
            runtime_tracking,
            Pinning::Pinned,
        )
    }

    pub(crate) fn new_with_pinning(
        id: SnapshotId,
        invalid: SnapshotIdSet,
        read_observer: Option<ReadObserver>,
        write_observer: Option<WriteObserver>,
        runtime_tracking: RuntimeTracking,
        pinning: Pinning,
    ) -> Self {
        let pin_handle = if pinning == Pinning::Pinned {
            snapshot_pinning::track_pinning(id, &invalid)
        } else {
            PinHandle::INVALID
        };
        Self {
            id: Cell::new(id),
            previous_ids: RefCell::new(SnapshotIdSet::new()),
            invalid: RefCell::new(invalid),
            pin_handle: Cell::new(pin_handle),
            disposed: Cell::new(false),
            read_observer: RefCell::new(read_observer),
            write_observer: RefCell::new(write_observer),
            modified: RefCell::new(HashMap::default()),
            last_write: Cell::new(None),
            on_dispose: Cell::new(None),
            runtime_tracking,
            pending_children: RefCell::new(HashSet::default()),
        }
    }

    // Becomes the state `new_with_pinning` makes for an untracked, unpinned
    // snapshot, in place. The modified map keeps its storage.
    pub(crate) fn restart_unpinned(
        &mut self,
        id: SnapshotId,
        invalid: SnapshotIdSet,
        read_observer: Option<ReadObserver>,
        write_observer: Option<WriteObserver>,
    ) {
        let Self {
            id: own_id,
            previous_ids,
            invalid: own_invalid,
            pin_handle,
            disposed,
            read_observer: own_read_observer,
            write_observer: own_write_observer,
            modified,
            last_write,
            on_dispose,
            runtime_tracking,
            pending_children,
        } = self;
        own_id.set(id);
        *previous_ids.get_mut() = SnapshotIdSet::new();
        *own_invalid.get_mut() = invalid;
        pin_handle.set(PinHandle::INVALID);
        disposed.set(false);
        *own_read_observer.get_mut() = read_observer;
        *own_write_observer.get_mut() = write_observer;
        modified.get_mut().clear();
        last_write.set(None);
        *on_dispose.get_mut() = None;
        *runtime_tracking = RuntimeTracking::Untracked;
        pending_children.get_mut().clear();
    }

    pub(crate) fn record_read(&self, state: &dyn StateObject) {
        let observer = self.read_observer.borrow().clone();
        if let Some(observer) = observer {
            observer(state);
        }
    }

    pub(crate) const fn last_write(&self) -> Option<WriteStamp> {
        self.last_write.get()
    }

    /// Notes that this snapshot sees the writes of the one it was taken from.
    pub(crate) fn see_writes_up_to(&self, last_write: Option<WriteStamp>) {
        self.last_write.set(last_write);
    }

    pub(crate) fn record_write(&self, state: Rc<dyn StateObject>, writer_id: SnapshotId) {
        let state_id = state.object_id();
        self.last_write.set(WriteStamp::next());

        let observer = {
            let mut modified = self.modified.borrow_mut();
            match modified.entry(state_id) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.insert((state, writer_id));
                    return;
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let Some(observer) = self.write_observer.borrow().clone() else {
                        entry.insert((state, writer_id));
                        return;
                    };
                    // A nested write must see the first write before the observer runs.
                    entry.insert((Rc::clone(&state), writer_id));
                    observer
                }
            }
        };
        observer(&*state);
    }

    pub(crate) fn dispose(&self) {
        if self.release() && self.runtime_tracking == RuntimeTracking::Tracked {
            close_snapshots_of(self);
        }
    }

    // Lets go of what the snapshot holds. Returns false once it is disposed.
    fn release(&self) -> bool {
        if self.disposed.replace(true) {
            return false;
        }
        snapshot_pinning::release_pinning(self.pin_handle.get());
        if let Some(on_dispose) = self.on_dispose.take() {
            on_dispose(self);
        }
        true
    }

    /// Retires what the snapshot and the nested ones applied to it wrote, so
    /// that nobody reads it once their ids are closed.
    pub(crate) fn abandon_writes(&self) {
        let _retiring = RetiredValuesScope::enter();
        let ids = self.own_ids();
        for (state, _) in self.modified.take().into_values() {
            state.records().free_written(&ids);
        }
    }

    fn own_ids(&self) -> SnapshotIdSet {
        self.previous_ids.borrow().set(self.id.get())
    }

    pub(crate) fn without_own_ids(&self, ids: &SnapshotIdSet) -> SnapshotIdSet {
        let ids = ids.clear(self.id.get());
        let previous = self.previous_ids.borrow();
        if previous.is_empty() {
            ids
        } else {
            ids.and_not(&previous)
        }
    }

    /// Goes on under a new id, the highest one: what the snapshot wrote so far
    /// stays as it is for a nested snapshot taken just before.
    pub(crate) fn advance(&self) {
        let before = self.id.get();
        let (id, _) = allocate_snapshot();
        let previous = self.previous_ids.borrow().set(before);
        self.previous_ids.replace(previous);
        let invalid = self.invalid.borrow().add_range(before.next(), id);
        self.invalid.replace(invalid);
        self.id.set(id);
    }

    /// Disposes the snapshot and leaves its writes to `parent`, the snapshot
    /// it was taken from. Its ids stay open until `parent` closes.
    pub(crate) fn hand_over(&self, parent: &Self) {
        let ids = parent.previous_ids.borrow().or(&self.own_ids());
        parent.previous_ids.replace(ids);
        // Neither the parent nor this snapshot saw the writes of both before.
        parent.last_write.set(WriteStamp::next());
        if parent.id.get() < self.id.get() {
            parent.advance();
        }
        self.release();
    }

    pub(crate) fn add_pending_child(&self, id: SnapshotId) {
        self.pending_children.borrow_mut().insert(id);
    }

    pub(crate) fn remove_pending_child(&self, id: SnapshotId) {
        self.pending_children.borrow_mut().remove(&id);
    }

    pub(crate) fn has_pending_children(&self) -> bool {
        !self.pending_children.borrow().is_empty()
    }

    pub(crate) fn pending_children(&self) -> Vec<SnapshotId> {
        self.pending_children.borrow().iter().copied().collect()
    }

    pub(crate) fn set_on_dispose<F>(&self, f: F)
    where
        F: FnOnce(&Self) + 'static,
    {
        self.on_dispose.set(Some(Box::new(f)));
    }
}
