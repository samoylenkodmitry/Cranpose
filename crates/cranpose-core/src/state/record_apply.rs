// Snapshot apply and conflict merge steps that do not depend on a state's value type.
// Out of line so every `SnapshotMutableState<T>` shares one compiled copy.

use std::{
    any::{Any, TypeId},
    cell::Ref,
    rc::Rc,
};

use super::{
    ApplyObserver, MutationPolicy, ObjectId, RecordChain, RecordValue, StateRecord,
    assert_record_chain,
};
use crate::{
    snapshot_id_set::SnapshotId,
    snapshot_v2::{advance_global_snapshot, allocate_record_id},
};

pub(super) trait RecordMerge {
    fn equivalent(&self, current: &dyn Any, applied: &dyn Any) -> bool;
    fn merge(
        &self,
        previous: &dyn Any,
        current: &dyn Any,
        applied: &dyn Any,
    ) -> Option<Box<dyn RecordValue>>;
}

impl<T: Clone + 'static> RecordMerge for &dyn MutationPolicy<T> {
    fn equivalent(&self, current: &dyn Any, applied: &dyn Any) -> bool {
        current
            .downcast_ref::<T>()
            .zip(applied.downcast_ref::<T>())
            .is_some_and(|(current, applied)| MutationPolicy::equivalent(*self, current, applied))
    }

    fn merge(
        &self,
        previous: &dyn Any,
        current: &dyn Any,
        applied: &dyn Any,
    ) -> Option<Box<dyn RecordValue>> {
        MutationPolicy::merge_boxed(*self, previous, current, applied)
    }
}

#[cfg(test)]
pub(crate) fn box_typed_merge<T: Clone + 'static>(
    previous: &dyn Any,
    current: &dyn Any,
    applied: &dyn Any,
    merge: impl FnOnce(&T, &T, &T) -> Option<T>,
) -> Option<Box<dyn RecordValue>> {
    let previous = previous.downcast_ref::<T>()?;
    let current = current.downcast_ref::<T>()?;
    let applied = applied.downcast_ref::<T>()?;
    merge(previous, current, applied).map(|value| -> Box<dyn RecordValue> { Box::new(value) })
}

fn record_any<'a>(
    guard: &'a Ref<'_, Option<Box<dyn RecordValue>>>,
    expected: TypeId,
) -> Option<&'a (dyn Any + 'static)> {
    let value: &'a (dyn Any + 'static) = &**guard.as_ref()?;
    (value.type_id() == expected).then_some(value)
}

#[cold]
fn log_merge_value_missing(which: &str, state: ObjectId, record: &StateRecord) {
    log::error!(
        "SnapshotMutableState::merge_records {which} record value missing or wrong type (state {state:?}, {which}_id={})",
        record.snapshot_id()
    );
}

fn finish_apply(
    observer: &ApplyObserver,
    records: &RecordChain,
    id: ObjectId,
    caller: &str,
    snapshot_id: SnapshotId,
) {
    if let Some(observer) = observer.get() {
        observer();
    }
    assert_record_chain(records, id, caller, Some(snapshot_id));
}

fn install_copy_as_head(
    records: &RecordChain,
    source: &StateRecord,
    expected: TypeId,
) -> Option<SnapshotId> {
    let value = source.cloned_value_of(expected)?;
    let new_id = allocate_record_id();
    let record = records.overwritable_head();
    record.set_boxed_value(value);
    record.set_tombstone(false);
    record.set_snapshot_id(new_id);
    advance_global_snapshot(new_id);
    Some(new_id)
}

#[inline(never)]
pub(super) fn promote_state_record(
    records: &RecordChain,
    id: ObjectId,
    observer: &ApplyObserver,
    child_id: SnapshotId,
    expected: TypeId,
) -> Result<(), &'static str> {
    let Some(record) = records.at(child_id) else {
        log::error!(
            "SnapshotMutableState::promote_record missing child record (state {id:?}, child_id={child_id})"
        );
        return Err("missing child record");
    };
    if install_copy_as_head(records, &record, expected).is_none() {
        log::error!(
            "SnapshotMutableState::promote_record child record value missing or wrong type (state {id:?}, child_id={child_id})"
        );
        return Err("child record value missing or wrong type");
    }
    finish_apply(observer, records, id, "promote_record", child_id);
    Ok(())
}

#[inline(never)]
pub(super) fn commit_merged_state_record(
    records: &RecordChain,
    id: ObjectId,
    observer: &ApplyObserver,
    merged: Rc<StateRecord>,
    expected: TypeId,
) -> Result<SnapshotId, &'static str> {
    let new_id = install_copy_as_head(records, &merged, expected).ok_or_else(|| {
        log::error!(
            "SnapshotMutableState::commit_merged_record merged record value missing or wrong type (state {id:?}, merged_id={})",
            merged.snapshot_id()
        );
        "merged record value missing or wrong type"
    })?;
    finish_apply(observer, records, id, "commit_merged_record", new_id);
    Ok(new_id)
}

#[inline(never)]
pub(super) fn merge_state_records(
    id: ObjectId,
    (previous, current, applied): (Rc<StateRecord>, Rc<StateRecord>, Rc<StateRecord>),
    expected: TypeId,
    policy: &dyn RecordMerge,
) -> Option<Rc<StateRecord>> {
    let current_guard = current.value.borrow();
    let Some(current_value) = record_any(&current_guard, expected) else {
        drop(current_guard);
        log_merge_value_missing("current", id, &current);
        return None;
    };
    let applied_guard = applied.value.borrow();
    let Some(applied_value) = record_any(&applied_guard, expected) else {
        drop(applied_guard);
        drop(current_guard);
        log_merge_value_missing("applied", id, &applied);
        return None;
    };
    if policy.equivalent(current_value, applied_value) {
        drop(applied_guard);
        drop(current_guard);
        return Some(current);
    }
    let previous_guard = previous.value.borrow();
    let Some(previous_value) = record_any(&previous_guard, expected) else {
        drop(previous_guard);
        drop(applied_guard);
        drop(current_guard);
        log_merge_value_missing("previous", id, &previous);
        return None;
    };
    let merged = policy.merge(previous_value, current_value, applied_value);
    drop(previous_guard);
    drop(applied_guard);
    drop(current_guard);
    merged.map(|value| StateRecord::with_boxed(applied.snapshot_id(), value))
}
