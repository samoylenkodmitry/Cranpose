#[cfg(test)]
use std::any::Any;

#[cfg(any(test, debug_assertions))]
use super::SlotInvariantError;
use super::{
    DeferredDrop, DetachedOwned, GroupRecord, PayloadAnchor, PayloadRecord, PayloadSlabs,
    PayloadType, PayloadValue, checked_usize_to_u32,
    chunked_slots::ChunkedSlots,
    runs::{RunEntry, RunList},
};
#[cfg(test)]
use super::{PayloadInit, PayloadKind};
use crate::collections::growth_slack::GrowthSlack;

// A payload's name: where its record lies in the slots.
impl RunEntry for u32 {
    const VACANT: Self = Self::MAX;

    #[inline]
    fn is_vacant(self) -> bool {
        self == Self::VACANT
    }

    #[inline]
    fn word(&mut self) -> &mut u32 {
        self
    }
}

#[derive(Default)]
pub(in crate::slot) struct PayloadStore {
    // What each group remembers: the slots of its records, in its order.
    names: RunList<u32>,
    slots: ChunkedSlots<PayloadRecord>,
    free: Vec<u32>,
    slabs: PayloadSlabs,
}

impl PayloadStore {
    pub(in crate::slot) fn len(&self) -> usize {
        self.names.len()
    }

    // Where the run of a new group starts.
    #[inline]
    pub(in crate::slot) fn end(&self) -> u32 {
        self.names.end()
    }

    #[inline]
    pub(in crate::slot) fn raw_len(&self) -> usize {
        self.names.raw_len()
    }

    #[inline]
    pub(in crate::slot) fn push_at_end(&mut self, payload: PayloadRecord) {
        let slot = Self::occupy(&mut self.slots, &mut self.free, payload);
        self.names.push_at_end(slot);
    }

    pub(in crate::slot) fn get(&self, place: usize) -> Option<&PayloadRecord> {
        let slot = *self.names.get(place)?;
        self.slots.slot(slot as usize)?.as_ref()
    }

    pub(in crate::slot) fn get_mut(&mut self, place: usize) -> Option<&mut PayloadRecord> {
        let slot = *self.names.get(place)?;
        self.slots.slot_mut(slot as usize)?.as_mut()
    }

    // The records of the run of `len` at `start`; `None` for one outside the
    // list.
    pub(in crate::slot) fn run(
        &self,
        start: u32,
        len: u32,
    ) -> Option<impl Iterator<Item = &PayloadRecord> + '_> {
        Some(self.records(self.names.run(start, len)?.iter().copied()))
    }

    fn records<'a>(
        &'a self,
        names: impl Iterator<Item = u32> + 'a,
    ) -> impl Iterator<Item = &'a PayloadRecord> + 'a {
        names.filter_map(|slot| self.slots.slot(slot as usize)?.as_ref())
    }

    // Every record, in the order of their places.
    pub(in crate::slot) fn iter(&self) -> impl Iterator<Item = &PayloadRecord> + '_ {
        self.records(self.names.entries())
    }

    // The record at each place of the list.
    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn places(&self) -> impl Iterator<Item = Option<&PayloadRecord>> + '_ {
        (0..self.names.places().len()).map(|place| self.get(place))
    }

    // Puts `payload` at `offset` of the run and returns where the run starts
    // then.
    pub(in crate::slot) fn insert(
        &mut self,
        start: u32,
        len: u32,
        offset: u32,
        payload: PayloadRecord,
    ) -> u32 {
        let slot = Self::occupy(&mut self.slots, &mut self.free, payload);
        self.names.insert(start, len, offset, slot)
    }

    // Moves the record at `found` of the run to `cursor` before it.
    pub(in crate::slot) fn rotate_to_cursor(
        &mut self,
        (start, len): (u32, u32),
        found: usize,
        cursor: usize,
    ) {
        if let Some(between) = self
            .names
            .run_mut(start, len)
            .and_then(|run| run.get_mut(cursor..=found))
        {
            between.rotate_right(1);
        }
    }

    // Moves the records of the run from `offset` on into `out`.
    pub(in crate::slot) fn take_from(
        &mut self,
        (start, len): (u32, u32),
        offset: u32,
        out: &mut Vec<PayloadRecord>,
    ) {
        let Self {
            names,
            slots,
            free,
            slabs,
        } = self;
        let Some(leaving) = names
            .run(start, len)
            .and_then(|run| run.get(offset as usize..))
        else {
            log::error!("payload store kept a run outside its list");
            return;
        };
        out.extend(
            leaving
                .iter()
                .filter_map(|&slot| Self::vacate(slots, free, slabs, slot)),
        );
        names.truncate(start, len, offset);
    }

    // Puts `payloads`, which come back, side by side into the list and
    // returns where they start.
    pub(in crate::slot) fn push_run(&mut self, payloads: Vec<PayloadRecord>) -> u32 {
        let Self {
            names,
            slots,
            free,
            slabs,
        } = self;
        names.push_run(payloads.into_iter().map(|mut payload| {
            if let PayloadValue::Boxed(boxed) = payload.value {
                payload.value = match boxed.downcast::<DetachedOwned>() {
                    Ok(detached) => slabs.insert_owned(detached.0),
                    Err(boxed) => PayloadValue::Boxed(boxed),
                };
            }
            Self::occupy(slots, free, payload)
        }))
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
            PayloadValue::Pooled(raw) => self.slabs.typed_ref::<T>(*raw),
        }
    }

    #[inline]
    pub(in crate::slot) fn resolve_owned<T: 'static>(
        &self,
        record: &PayloadRecord,
    ) -> Option<crate::Owned<T>> {
        match &record.value {
            PayloadValue::Pooled(raw) => self
                .slabs
                .owned(*raw)
                .and_then(crate::Owned::<T>::from_any_rc),
            PayloadValue::Boxed(value) => value.downcast_ref::<crate::Owned<T>>().cloned(),
        }
    }

    #[inline]
    pub(in crate::slot) fn value_ref<T: 'static>(
        &self,
        place: usize,
    ) -> Option<Result<&T, (PayloadAnchor, &'static PayloadType)>> {
        let record = self.get(place)?;
        let resolved = match &record.value {
            PayloadValue::Pooled(raw) => self.slabs.typed_ref::<T>(*raw),
            PayloadValue::Boxed(value) => value.downcast_ref::<T>(),
        };
        Some(resolved.ok_or_else(|| (record.anchor(), record.payload_type)))
    }

    #[inline]
    pub(in crate::slot) fn value_mut<T: 'static>(
        &mut self,
        place: usize,
    ) -> Option<Result<&mut T, (PayloadAnchor, &'static PayloadType)>> {
        let slot = *self.names.get(place)?;
        let record = self.slots.slot_mut(slot as usize)?.as_mut()?;
        let anchor = record.anchor();
        let payload_type = record.payload_type;
        let resolved = match &mut record.value {
            PayloadValue::Pooled(raw) => self.slabs.typed_mut::<T>(*raw),
            PayloadValue::Boxed(value) => value.downcast_mut::<T>(),
        };
        Some(resolved.ok_or((anchor, payload_type)))
    }

    #[cfg(test)]
    #[inline]
    pub(in crate::slot) fn value_at<T: 'static>(
        &self,
        index: usize,
    ) -> Option<Result<&T, (PayloadAnchor, &'static PayloadType)>> {
        self.value_ref::<T>(index)
    }

    #[cfg(test)]
    pub(in crate::slot) fn replace_record_value(
        &mut self,
        index: usize,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> Box<dyn Any> {
        let slot = *self
            .names
            .get(index)
            .expect("test payload index should resolve");
        let new_value = init.make_value(&mut self.slabs);
        let record = self.slots[slot as usize]
            .as_mut()
            .expect("test payload slot should be occupied");
        let old_value = std::mem::replace(&mut record.value, new_value);
        record.payload_type = init.payload_type();
        record.source = init.source();
        record.set_kind(kind);
        match old_value {
            PayloadValue::Boxed(value) => value,
            PayloadValue::Pooled(raw) => self
                .slabs
                .take_detached(raw)
                .expect("replaced pooled payload slot must exist"),
        }
    }

    // The effects of `runs`, in their order.
    pub(in crate::slot) fn take_effect_drops(
        &mut self,
        runs: impl Iterator<Item = (u32, u32)>,
    ) -> Vec<DeferredDrop> {
        let mut drops = Vec::new();
        let Self {
            names,
            slots,
            slabs,
            ..
        } = self;
        for &slot in runs
            .filter_map(|(start, len)| names.run(start, len))
            .flatten()
        {
            if let Some(Some(payload)) = slots.slot_mut(slot as usize)
                && let Some(fresh) = payload.payload_type.fresh
            {
                let replacement = slabs.insert_owned(fresh());
                let old = std::mem::replace(&mut payload.value, replacement);
                match old {
                    PayloadValue::Boxed(value) => drops.push(DeferredDrop::payload(value)),
                    PayloadValue::Pooled(raw) => {
                        if let Some(drop) = slabs.take_drop(raw) {
                            drops.push(drop);
                        }
                    }
                }
            }
        }
        drops
    }

    // Empties the store and returns the values of `runs`, in their order.
    pub(in crate::slot) fn take_all_drops(
        &mut self,
        runs: impl Iterator<Item = (u32, u32)>,
    ) -> Vec<DeferredDrop> {
        let mut drops = Vec::with_capacity(self.names.len());
        let Self {
            names,
            slots,
            free,
            slabs,
        } = self;
        for &slot in runs
            .filter_map(|(start, len)| names.run(start, len))
            .flatten()
        {
            let Some(payload) = slots.slot_mut(slot as usize).and_then(Option::take) else {
                continue;
            };
            match payload.value {
                PayloadValue::Boxed(value) => drops.push(DeferredDrop::payload(value)),
                PayloadValue::Pooled(raw) => {
                    if let Some(drop) = slabs.take_drop(raw) {
                        drops.push(drop);
                    }
                }
            }
        }
        names.clear();
        slots.clear();
        free.clear();
        slabs.clear();
        drops
    }

    #[inline]
    pub(in crate::slot) fn has_vacant_places(&self) -> bool {
        self.names.has_vacant_places()
    }

    // Ends a pass and answers whether `pack` pays; see `RunList::ends_pass`.
    pub(in crate::slot) fn ends_pass(&mut self, groups: usize) -> bool {
        self.names.ends_pass(groups)
    }

    // Moves the names of the records together.
    pub(in crate::slot) fn pack(&mut self, groups: &mut [GroupRecord]) {
        self.names.pack(groups, |group| {
            (&mut group.payload_start, group.payload_len)
        });
    }

    pub(in crate::slot) fn compact(&mut self, groups: &mut [GroupRecord]) {
        self.pack(groups);
        let Self {
            names,
            slots,
            free,
            slabs,
        } = self;
        if !free.is_empty() {
            let mut dense = ChunkedSlots::with_exact_capacity(names.len());
            for slot in names.entries_mut() {
                let Some(payload) = slots.slot_mut(*slot as usize).and_then(Option::take) else {
                    log::error!("payload store found vacant slot {slot} during compaction");
                    continue;
                };
                *slot = checked_usize_to_u32(dense.push(Some(payload)), "payload slot");
            }
            *slots = dense;
            *free = Vec::new();
        }
        names.shrink_to_fit();
        slots.shrink_to_fit();
        slabs.compact_with(|remap| {
            for payload in slots.iter_mut().flatten() {
                remap(&mut payload.value);
            }
        });
    }

    pub(in crate::slot) fn capacity(&self) -> usize {
        self.slots.capacity()
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        self.names.heap_bytes()
            + self.free.capacity() * size_of::<u32>()
            + self.slots.heap_bytes()
            + self.slabs.heap_bytes()
    }

    #[inline]
    fn occupy(
        slots: &mut ChunkedSlots<PayloadRecord>,
        free: &mut Vec<u32>,
        payload: PayloadRecord,
    ) -> u32 {
        if !free.is_empty() {
            return Self::occupy_free(slots, free, payload);
        }
        checked_usize_to_u32(slots.push(Some(payload)), "payload slot")
    }

    #[cold]
    #[inline(never)]
    fn occupy_free(
        slots: &mut ChunkedSlots<PayloadRecord>,
        free: &mut Vec<u32>,
        payload: PayloadRecord,
    ) -> u32 {
        while let Some(slot) = free.pop() {
            match slots.slot_mut(slot as usize) {
                Some(entry @ None) => {
                    *entry = Some(payload);
                    return slot;
                }
                _ => log::error!("payload store skipped unusable free slot {slot}"),
            }
        }
        checked_usize_to_u32(slots.push(Some(payload)), "payload slot")
    }

    fn vacate(
        slots: &mut ChunkedSlots<PayloadRecord>,
        free: &mut Vec<u32>,
        slabs: &mut PayloadSlabs,
        slot: u32,
    ) -> Option<PayloadRecord> {
        let Some(mut payload) = slots.slot_mut(slot as usize).and_then(Option::take) else {
            log::error!("payload store ignored removal of vacant slot {slot}");
            return None;
        };
        if let PayloadValue::Pooled(raw) = payload.value {
            if let Some(boxed) = slabs.take_detached(raw) {
                payload.value = PayloadValue::Boxed(boxed);
            } else {
                log::error!("payload store missing pooled slot during vacate");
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
        if !self.names.counts_its_vacant_places() {
            return Err(Self::mismatch(
                "the list must count its vacant places",
                self.names.places().len(),
                self.names.len(),
            ));
        }
        for (index, slot) in self.names.entries().enumerate() {
            let slot = slot as usize;
            let Some(Some(_)) = self.slots.slot(slot) else {
                return Err(Self::mismatch(
                    "a payload's name must name an occupied slot",
                    index,
                    slot,
                ));
            };
            if mem::replace(&mut claimed[slot], true) {
                return Err(Self::mismatch(
                    "one name must name a payload slot",
                    index,
                    slot,
                ));
            }
        }
        for (index, &slot) in self.free.iter().enumerate() {
            let slot = slot as usize;
            let Some(None) = self.slots.slot(slot) else {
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
        let claimed_len = self.names.len() + self.free.len();
        if claimed_len != self.slots.len() {
            return Err(Self::mismatch(
                "every payload slot must be named or free",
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
        self.names.trim_growth_slack();
        self.slots.trim_growth_slack();
        self.slabs.trim_growth_slack();
    }
}
