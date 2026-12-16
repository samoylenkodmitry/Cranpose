#[cfg(test)]
use std::any::Any;
use std::ops::Range;

#[cfg(any(test, debug_assertions))]
use super::SlotInvariantError;
use super::{
    DeferredDrop, PayloadAnchor, PayloadRecord, PayloadSlabs, PayloadType, PayloadValue,
    checked_usize_to_u32, segments::SegmentItems,
};
#[cfg(test)]
use super::{PayloadInit, PayloadKind};
use crate::collections::growth_slack::GrowthSlack;

const ORDER_ENTRY_BYTES: usize = size_of::<u32>();

#[derive(Default)]
pub(in crate::slot) struct PayloadStore {
    order: Vec<u32>,
    slots: Vec<Option<PayloadRecord>>,
    free: Vec<u32>,
    slabs: PayloadSlabs,
    #[cfg(any(test, feature = "leak-debug"))]
    shift_bytes: usize,
}

impl PayloadStore {
    pub(in crate::slot) fn len(&self) -> usize {
        self.order.len()
    }

    pub(in crate::slot) fn get(&self, index: usize) -> Option<&PayloadRecord> {
        let slot = *self.order.get(index)?;
        self.slots.get(slot as usize)?.as_ref()
    }

    pub(in crate::slot) fn get_mut(&mut self, index: usize) -> Option<&mut PayloadRecord> {
        let slot = *self.order.get(index)?;
        self.slots.get_mut(slot as usize)?.as_mut()
    }

    pub(in crate::slot) fn range(
        &self,
        range: Range<usize>,
    ) -> impl Iterator<Item = &PayloadRecord> + '_ {
        self.order
            .get(range)
            .unwrap_or_default()
            .iter()
            .filter_map(|&slot| self.slots.get(slot as usize)?.as_ref())
    }

    pub(in crate::slot) fn iter(&self) -> impl Iterator<Item = &PayloadRecord> + '_ {
        self.range(0..self.order.len())
    }

    #[cfg(test)]
    pub(in crate::slot) fn for_each_mut(&mut self, mut visit: impl FnMut(&mut PayloadRecord)) {
        for &slot in &self.order {
            if let Some(Some(payload)) = self.slots.get_mut(slot as usize) {
                visit(payload);
            }
        }
    }

    pub(in crate::slot) fn slabs_mut(&mut self) -> &mut PayloadSlabs {
        &mut self.slabs
    }

    #[cfg(test)]
    pub(in crate::slot) fn record_value_ref<'a, T: 'static>(
        &'a self,
        record: &'a PayloadRecord,
    ) -> Option<&'a T> {
        match &record.value {
            PayloadValue::Boxed(value) => value.downcast_ref::<T>(),
            PayloadValue::Slab(slot) => self.slabs.get::<T>(*slot),
        }
    }

    #[inline]
    pub(in crate::slot) fn value_at<T: 'static>(
        &self,
        index: usize,
    ) -> Option<Result<&T, (PayloadAnchor, &'static PayloadType)>> {
        let record = self.get(index)?;
        let resolved = match &record.value {
            PayloadValue::Boxed(value) => value.downcast_ref::<T>(),
            PayloadValue::Slab(slot) => self.slabs.get::<T>(*slot),
        };
        Some(resolved.ok_or((record.anchor, record.payload_type)))
    }

    #[inline]
    pub(in crate::slot) fn value_at_mut<T: 'static>(
        &mut self,
        index: usize,
    ) -> Option<Result<&mut T, (PayloadAnchor, &'static PayloadType)>> {
        let slot = *self.order.get(index)?;
        let record = self.slots.get_mut(slot as usize)?.as_mut()?;
        let anchor = record.anchor;
        let payload_type = record.payload_type;
        let resolved = match &mut record.value {
            PayloadValue::Boxed(value) => value.downcast_mut::<T>(),
            PayloadValue::Slab(slab_slot) => self.slabs.slot_mut::<T>(*slab_slot),
        };
        Some(resolved.ok_or((anchor, payload_type)))
    }

    #[cfg(test)]
    pub(in crate::slot) fn replace_record_value(
        &mut self,
        index: usize,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> Box<dyn Any> {
        let slot = *self
            .order
            .get(index)
            .expect("test payload index should resolve");
        let new_value = init.make_value(&mut self.slabs);
        let record = self.slots[slot as usize]
            .as_mut()
            .expect("test payload slot should be occupied");
        let old_value = std::mem::replace(&mut record.value, new_value);
        record.payload_type = init.payload_type();
        record.source = init.source();
        record.kind = kind;
        match old_value {
            PayloadValue::Boxed(value) => value,
            PayloadValue::Slab(slab_slot) => self
                .slabs
                .take_boxed(slab_slot)
                .expect("replaced payload slab slot must exist"),
        }
    }

    pub(in crate::slot) fn take_effect_drops(&mut self) -> Vec<DeferredDrop> {
        let mut drops = Vec::new();
        let Self {
            order,
            slots,
            slabs,
            ..
        } = self;
        for &slot in order.iter() {
            if let Some(Some(payload)) = slots.get_mut(slot as usize)
                && let Some(fresh) = payload.payload_type.fresh
            {
                let old = std::mem::replace(&mut payload.value, PayloadValue::Boxed(fresh()));
                let boxed = match old {
                    PayloadValue::Boxed(value) => Some(value),
                    PayloadValue::Slab(slab_slot) => slabs.take_boxed(slab_slot),
                };
                if let Some(value) = boxed {
                    drops.push(DeferredDrop::payload(value));
                }
            }
        }
        drops
    }

    #[cfg(test)]
    pub(in crate::slot) fn drain_rev(&mut self, sink: impl FnMut(PayloadRecord)) {
        let Self {
            order,
            slots,
            free,
            slabs,
            ..
        } = self;
        order
            .drain(..)
            .rev()
            .filter_map(|slot| slots.get_mut(slot as usize)?.take())
            .for_each(sink);
        slots.clear();
        free.clear();
        slabs.clear();
    }

    pub(in crate::slot) fn drain_rev_drops(&mut self, mut sink: impl FnMut(DeferredDrop)) {
        let Self {
            order,
            slots,
            free,
            slabs,
            ..
        } = self;
        for slot in order.drain(..).rev() {
            let Some(payload) = slots.get_mut(slot as usize).and_then(Option::take) else {
                continue;
            };
            match payload.value {
                PayloadValue::Boxed(value) => sink(DeferredDrop::payload(value)),
                PayloadValue::Slab(slab_slot) => {
                    if let Some(value) = slabs.take_deferred_drop_boxed(slab_slot) {
                        sink(DeferredDrop::payload(value));
                    }
                }
            }
        }
        slots.clear();
        free.clear();
        slabs.clear();
    }

    pub(in crate::slot) fn split_off_order_into(&mut self, index: usize, out: &mut Vec<u32>) {
        debug_assert!(
            out.is_empty(),
            "split_off_order_into expects an empty buffer"
        );
        out.extend(self.order.drain(index..));
        self.note_shift(out.len());
    }

    pub(in crate::slot) fn append_order_from(&mut self, parked: &mut Vec<u32>) {
        self.note_shift(parked.len());
        self.order.append(parked);
    }

    pub(in crate::slot) fn compact(&mut self) {
        if !self.free.is_empty() {
            let mut dense = Vec::with_capacity(self.order.len());
            let Self { order, slots, .. } = self;
            order.retain_mut(|slot| {
                let Some(payload) = slots.get_mut(*slot as usize).and_then(Option::take) else {
                    log::error!("payload store dropped vacant slot {slot} during compaction");
                    return false;
                };
                *slot = checked_usize_to_u32(dense.len(), "payload slot");
                dense.push(Some(payload));
                true
            });
            self.slots = dense;
            self.free = Vec::new();
        }
        self.order.shrink_to_fit();
        self.slots.shrink_to_fit();
        self.free.shrink_to_fit();
        self.slabs.compact();
    }

    pub(in crate::slot) fn capacity(&self) -> usize {
        self.slots.capacity()
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        (self.order.capacity() + self.free.capacity()) * ORDER_ENTRY_BYTES
            + self.slots.capacity() * size_of::<Option<PayloadRecord>>()
            + self.slabs.heap_bytes()
    }

    #[cfg(any(test, feature = "leak-debug"))]
    pub(in crate::slot) fn shift_bytes(&self) -> usize {
        self.shift_bytes
    }

    #[cfg(any(test, feature = "leak-debug"))]
    fn note_shift(&mut self, entries: usize) {
        self.shift_bytes = self
            .shift_bytes
            .saturating_add(entries.saturating_mul(ORDER_ENTRY_BYTES));
    }

    #[cfg(not(any(test, feature = "leak-debug")))]
    fn note_shift(&mut self, _entries: usize) {}

    fn occupy(
        slots: &mut Vec<Option<PayloadRecord>>,
        free: &mut Vec<u32>,
        payload: PayloadRecord,
    ) -> u32 {
        while let Some(slot) = free.pop() {
            match slots.get_mut(slot as usize) {
                Some(entry @ None) => {
                    *entry = Some(payload);
                    return slot;
                }
                _ => log::error!("payload store skipped unusable free slot {slot}"),
            }
        }
        let slot = checked_usize_to_u32(slots.len(), "payload slot");
        slots.push(Some(payload));
        slot
    }

    fn vacate(
        slots: &mut [Option<PayloadRecord>],
        free: &mut Vec<u32>,
        slabs: &mut PayloadSlabs,
        slot: u32,
    ) -> Option<PayloadRecord> {
        let Some(mut payload) = slots.get_mut(slot as usize).and_then(Option::take) else {
            log::error!("payload store ignored removal of vacant slot {slot}");
            return None;
        };
        if let PayloadValue::Slab(slab_slot) = payload.value {
            if let Some(boxed) = slabs.take_boxed(slab_slot) {
                payload.value = PayloadValue::Boxed(boxed);
            } else {
                log::error!("payload store missing slab slot during vacate");
                payload.value = PayloadValue::Boxed(Box::new(()));
            }
        }
        free.push(slot);
        Some(payload)
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn validate_integrity(&self) -> Result<(), SlotInvariantError> {
        use std::mem;

        let mut claimed = vec![false; self.slots.len()];
        for (index, &slot) in self.order.iter().enumerate() {
            let slot = slot as usize;
            let Some(Some(_)) = self.slots.get(slot) else {
                return Err(Self::mismatch(
                    "payload order entry must name an occupied slot",
                    index,
                    slot,
                ));
            };
            if mem::replace(&mut claimed[slot], true) {
                return Err(Self::mismatch(
                    "payload slot must appear once in the order",
                    index,
                    slot,
                ));
            }
        }
        for (index, &slot) in self.free.iter().enumerate() {
            let slot = slot as usize;
            let Some(None) = self.slots.get(slot) else {
                return Err(Self::mismatch(
                    "free payload slot must be vacant",
                    index,
                    slot,
                ));
            };
            if mem::replace(&mut claimed[slot], true) {
                return Err(Self::mismatch(
                    "free payload slot must appear once",
                    index,
                    slot,
                ));
            }
        }
        let claimed_len = self.order.len() + self.free.len();
        if claimed_len != self.slots.len() {
            return Err(Self::mismatch(
                "every payload slot must be ordered or free",
                self.slots.len(),
                claimed_len,
            ));
        }
        Ok(())
    }

    #[cfg(any(test, debug_assertions))]
    fn mismatch(detail: &'static str, expected: usize, actual: usize) -> SlotInvariantError {
        SlotInvariantError::PayloadStoreMismatch {
            detail,
            expected,
            actual,
        }
    }
}

impl GrowthSlack for PayloadStore {
    fn trim_growth_slack(&mut self) {
        self.order.trim_growth_slack();
        self.slots.trim_growth_slack();
    }
}

impl SegmentItems for PayloadStore {
    type Item = PayloadRecord;

    fn item_count(&self) -> usize {
        self.order.len()
    }

    #[cfg(any(test, debug_assertions))]
    fn item(&self, index: usize) -> Option<&PayloadRecord> {
        self.get(index)
    }

    fn insert_item(&mut self, index: usize, payload: PayloadRecord) {
        let slot = Self::occupy(&mut self.slots, &mut self.free, payload);
        self.note_shift(self.order.len().saturating_sub(index));
        self.order.insert(index, slot);
    }

    fn remove_items(&mut self, range: Range<usize>) -> Vec<PayloadRecord> {
        self.note_shift(self.order.len().saturating_sub(range.end));
        let Self {
            order,
            slots,
            free,
            slabs,
            ..
        } = self;
        order
            .drain(range)
            .filter_map(|slot| Self::vacate(slots, free, slabs, slot))
            .collect()
    }

    fn insert_items(&mut self, index: usize, payloads: Vec<PayloadRecord>) {
        self.note_shift(self.order.len().saturating_sub(index));
        let Self {
            order, slots, free, ..
        } = self;
        order.splice(
            index..index,
            payloads
                .into_iter()
                .map(|payload| Self::occupy(slots, free, payload)),
        );
    }

    fn rotate_items_right(&mut self, range: Range<usize>, count: usize) {
        let Some(entries) = self.order.get_mut(range) else {
            log::error!(
                "payload store ignored rotation outside {} entries",
                self.order.len()
            );
            return;
        };
        let moved = entries.len();
        entries.rotate_right(count);
        self.note_shift(moved);
    }
}

#[cfg(test)]
#[path = "tests/payload_store_tests.rs"]
mod tests;
