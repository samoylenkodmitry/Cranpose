// Out-of-line parent-data side-table updates and deferred drops that run after
// the applier borrow used to bind layout children ends.

use crate::modifier::SharedParentData;

#[derive(Default)]
pub(in crate::layout) struct DeferredParentDataDrop(bool);

impl DeferredParentDataDrop {
    #[inline]
    pub(super) fn defer(&mut self, dropped: SharedParentData) {
        self.0 = true;
        push_dropped_parent_data(dropped);
    }

    #[inline]
    pub(in crate::layout) fn finish(self) {
        if self.0 {
            drain_dropped_parent_data();
        }
    }
}

#[inline(never)]
pub(super) fn insert_parent_data_entry(key: usize, data: SharedParentData) {
    crate::thread_state::with(|s| {
        s.child_parent_data.borrow_mut().insert(key, data);
    });
}

#[inline(never)]
pub(super) fn replace_parent_data_entry(
    key: usize,
    data: SharedParentData,
) -> Option<SharedParentData> {
    crate::thread_state::with(|s| {
        let mut map = s.child_parent_data.borrow_mut();
        if let Some(existing) = map.get_mut(&key) {
            if existing.same(&data) {
                return None;
            }
            return Some(std::mem::replace(existing, data));
        }
        map.insert(key, data)
    })
}

#[cold]
#[inline(never)]
pub(super) fn remove_parent_data_entry(key: usize) -> Option<SharedParentData> {
    crate::thread_state::with(|s| s.child_parent_data.borrow_mut().remove(&key))
}

#[cold]
#[inline(never)]
fn push_dropped_parent_data(dropped: SharedParentData) {
    crate::thread_state::with(|state| {
        state.dropped_parent_data.borrow_mut().push(dropped);
    });
}

#[cold]
#[inline(never)]
fn drain_dropped_parent_data() {
    let mut kept = Vec::new();
    loop {
        let mut batch = crate::thread_state::with(|state| {
            std::mem::take(&mut *state.dropped_parent_data.borrow_mut())
        });
        if batch.is_empty() {
            if batch.capacity() > kept.capacity() {
                kept = batch;
            }
            break;
        }
        batch.clear();
        if batch.capacity() > kept.capacity() {
            kept = batch;
        }
    }
    if kept.capacity() > 0 {
        crate::thread_state::with(|state| {
            let mut slot = state.dropped_parent_data.borrow_mut();
            if kept.capacity() > slot.capacity() {
                *slot = kept;
            }
        });
    }
}
