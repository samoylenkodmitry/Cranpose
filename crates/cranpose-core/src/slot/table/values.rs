use std::fmt;

use super::{
    super::{PayloadRecord, PayloadType, ValueSlotId},
    SlotTable,
};
use crate::{AnchorId, slot::PayloadAnchor};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueSlotError {
    ForeignTable {
        table_storage_id: usize,
        slot_storage_id: usize,
    },
    InactiveAnchor {
        anchor: PayloadAnchor,
    },
    InactiveOwner {
        anchor: PayloadAnchor,
        owner: AnchorId,
    },
    PayloadIndexOutOfRange {
        anchor: PayloadAnchor,
        owner: AnchorId,
        group_index: usize,
        payload_index: usize,
        payload_len: usize,
        payload_count: usize,
    },
    AnchorMismatch {
        expected: PayloadAnchor,
        actual: PayloadAnchor,
    },
    TypeMismatch {
        anchor: PayloadAnchor,
        expected: &'static str,
        actual: &'static PayloadType,
    },
}

impl ValueSlotError {
    // One panic site for every value type's read: inlined at each read, the
    // message's formatting repeats in each of their copies.
    #[cold]
    #[inline(never)]
    fn fail(&self) -> ! {
        panic!("{self}")
    }
}

impl fmt::Display for ValueSlotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignTable {
                table_storage_id,
                slot_storage_id,
            } => write!(
                f,
                "value slot belongs to storage {slot_storage_id}, not slot table storage {table_storage_id}"
            ),
            Self::InactiveAnchor { anchor } => {
                write!(f, "value slot anchor {anchor:?} is not active")
            }
            Self::InactiveOwner { anchor, owner } => write!(
                f,
                "value slot anchor {anchor:?} points at inactive owner {owner:?}"
            ),
            Self::PayloadIndexOutOfRange {
                anchor,
                owner,
                group_index,
                payload_index,
                payload_len,
                payload_count,
            } => write!(
                f,
                "value slot anchor {anchor:?} points at payload index {payload_index} for owner {owner:?} in group {group_index}, but the group has {payload_len} payloads and the table has {payload_count} payload records"
            ),
            Self::AnchorMismatch { expected, actual } => write!(
                f,
                "value slot anchor mismatch: expected {expected:?}, found {actual:?}"
            ),
            Self::TypeMismatch {
                anchor,
                expected,
                actual,
            } => write!(
                f,
                "value slot {anchor:?} has type {}, not {expected}",
                (actual.type_name)()
            ),
        }
    }
}

impl std::error::Error for ValueSlotError {}

#[derive(Clone, Copy)]
struct CheckedValueSlot {
    #[cfg(test)]
    group_index: usize,
    #[cfg(test)]
    payload_index: usize,
    absolute_payload_index: usize,
}

impl SlotTable {
    fn checked_value_slot(
        &self,
        slot: ValueSlotId,
    ) -> Result<(CheckedValueSlot, &PayloadRecord), ValueSlotError> {
        if slot.storage_id() != self.storage_id() {
            return Err(ValueSlotError::ForeignTable {
                table_storage_id: self.storage_id(),
                slot_storage_id: slot.storage_id(),
            });
        }
        let (owner, payload_index) = self
            .payload_anchors
            .active_location(slot.anchor())
            .ok_or_else(|| ValueSlotError::InactiveAnchor {
                anchor: slot.anchor(),
            })?;
        let group_index =
            self.active_group_index(owner)
                .ok_or_else(|| ValueSlotError::InactiveOwner {
                    anchor: slot.anchor(),
                    owner,
                })?;
        let group = &self.groups[group_index];
        let payload_start = group.payload_start as usize;
        let payload_len = group.payload_len as usize;
        let absolute_payload_index = payload_start.saturating_add(payload_index);
        let record = if payload_index < payload_len {
            self.payloads.get(absolute_payload_index)
        } else {
            None
        };
        let Some(record) = record else {
            return Err(ValueSlotError::PayloadIndexOutOfRange {
                anchor: slot.anchor(),
                owner,
                group_index,
                payload_index,
                payload_len,
                payload_count: self.payloads.len(),
            });
        };
        if record.anchor() != slot.anchor() {
            return Err(ValueSlotError::AnchorMismatch {
                expected: slot.anchor(),
                actual: record.anchor(),
            });
        }
        Ok((
            CheckedValueSlot {
                #[cfg(test)]
                group_index,
                #[cfg(test)]
                payload_index,
                absolute_payload_index,
            },
            record,
        ))
    }

    // The index of the slot's payload record when `record` names it.
    #[inline]
    fn recorded_index(&self, slot: ValueSlotId, record: Option<usize>) -> Option<usize> {
        record.filter(|&index| {
            slot.storage_id() == self.storage_id()
                && self
                    .payloads
                    .get(index)
                    .is_some_and(|payload| payload.anchor() == slot.anchor())
        })
    }

    // The index found through the slot's anchor; a slot that names no active
    // record fails.
    #[inline(never)]
    fn anchored_value_record_index(&self, slot: ValueSlotId) -> usize {
        match self.checked_value_slot(slot) {
            Ok((checked, _)) => checked.absolute_payload_index,
            Err(error) => error.fail(),
        }
    }

    #[cfg(test)]
    pub(crate) fn try_value_at<T: 'static>(
        &self,
        slot: ValueSlotId,
        record: Option<usize>,
    ) -> Result<&T, ValueSlotError> {
        let index = match self.recorded_index(slot, record) {
            Some(index) => index,
            None => self.checked_value_slot(slot)?.0.absolute_payload_index,
        };
        match self.payloads.value_at::<T>(index) {
            Some(Ok(value)) => Ok(value),
            Some(Err((anchor, actual))) => Err(ValueSlotError::TypeMismatch {
                anchor,
                expected: std::any::type_name::<T>(),
                actual,
            }),
            None => Err(ValueSlotError::InactiveAnchor {
                anchor: slot.anchor(),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn read_value<T: 'static>(&self, slot: ValueSlotId) -> &T {
        self.value_at(slot, None)
    }

    // Non-generic lookups keep per-type monomorphizations down to the downcast alone.
    #[inline]
    fn value_record_index(&self, slot: ValueSlotId, record: Option<usize>) -> usize {
        self.recorded_index(slot, record)
            .unwrap_or_else(|| self.anchored_value_record_index(slot))
    }

    #[inline]
    fn value_record(&self, slot: ValueSlotId, record: Option<usize>) -> &PayloadRecord {
        let index = self.value_record_index(slot, record);
        match self.payloads.get(index) {
            Some(payload) => payload,
            None => fail_inactive_anchor(slot),
        }
    }

    #[inline]
    pub(crate) fn owned_at<T: 'static>(
        &self,
        slot: ValueSlotId,
        record: Option<usize>,
    ) -> crate::Owned<T> {
        let payload = self.value_record(slot, record);
        if let Some(owned) = self.payloads.resolve_owned::<T>(payload) {
            return owned;
        }
        fail_type_mismatch(
            &payload.anchor(),
            &payload.payload_type,
            std::any::type_name::<crate::Owned<T>>(),
        )
    }

    #[inline]
    pub(crate) fn value_at<T: 'static>(&self, slot: ValueSlotId, record: Option<usize>) -> &T {
        let index = self.value_record_index(slot, record);
        match self.payloads.value_ref::<T>(index) {
            Some(Ok(typed)) => typed,
            Some(Err((anchor, payload_type))) => {
                fail_type_mismatch(&anchor, &payload_type, std::any::type_name::<T>())
            }
            None => fail_inactive_anchor(slot),
        }
    }

    #[inline]
    pub(crate) fn value_at_mut<T: 'static>(
        &mut self,
        slot: ValueSlotId,
        record: Option<usize>,
    ) -> &mut T {
        let index = self.value_record_index(slot, record);
        self.value_at_mut_by_index(slot, index)
    }

    // Read path when the caller just resolved `record` for `slot` on `self`.
    #[inline]
    pub(crate) fn value_at_mut_known<T: 'static>(
        &mut self,
        slot: ValueSlotId,
        record: Option<usize>,
    ) -> &mut T {
        let index = match record {
            Some(index) => {
                #[cfg(any(test, debug_assertions))]
                debug_assert_eq!(
                    self.recorded_index(slot, Some(index)),
                    Some(index),
                    "known value slot record index must match active payload anchor"
                );
                index
            }
            None => self.anchored_value_record_index(slot),
        };
        self.value_at_mut_by_index(slot, index)
    }

    #[inline]
    fn value_at_mut_by_index<T: 'static>(&mut self, slot: ValueSlotId, index: usize) -> &mut T {
        match self.payloads.value_mut::<T>(index) {
            Some(Ok(typed)) => typed,
            Some(Err((anchor, payload_type))) => {
                fail_type_mismatch(&anchor, &payload_type, std::any::type_name::<T>())
            }
            None => fail_inactive_anchor(slot),
        }
    }

    #[cfg(test)]
    pub(crate) fn try_write_value<T: 'static>(
        &mut self,
        slot: ValueSlotId,
        value: T,
    ) -> Result<(), ValueSlotError> {
        let (checked, record) = self.checked_value_slot(slot)?;
        let kind = record.kind();
        drop(self.replace_payload_value(checked.group_index, checked.payload_index, kind, value));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn write_value<T: 'static>(&mut self, slot: ValueSlotId, value: T) {
        self.try_write_value(slot, value)
            .unwrap_or_else(|error| error.fail());
    }
}

#[cold]
#[inline(never)]
fn fail_inactive_anchor(slot: ValueSlotId) -> ! {
    ValueSlotError::InactiveAnchor {
        anchor: slot.anchor(),
    }
    .fail()
}

// One panic site for every value type's mismatch. It takes the record's
// fields by reference, so a read loads them only when it fails.
#[cold]
#[inline(never)]
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "each read passes the fields' addresses and loads nothing: GPU wasm 33 KB smaller"
)]
fn fail_type_mismatch(
    anchor: &PayloadAnchor,
    actual: &&'static PayloadType,
    expected: &'static str,
) -> ! {
    ValueSlotError::TypeMismatch {
        anchor: *anchor,
        expected,
        actual,
    }
    .fail()
}
