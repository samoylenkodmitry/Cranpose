#[cfg(test)]
use super::super::payload_make;
use super::super::{
    GroupKeySeed, PayloadAnchor, PayloadInit, PayloadKind, PayloadRecord, PayloadSlabs,
    PayloadValue, SlotWriteSession, ValueSlotId, payload_make_owned,
};
use crate::{Key, Owned};

const RECOVERY_VALUE_SLOT_STATIC_KEY: Key = Key(u64::MAX);

impl SlotWriteSession<'_> {
    #[cfg(test)]
    pub(crate) fn value_slot_with_kind<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> ValueSlotId {
        let mut make = payload_make(init);
        self.value_slot_with_kind_dyn(kind, &mut PayloadInit::new::<T>(source, &mut make))
            .0
    }

    /// The value slot at the cursor, its payload record's index and its
    /// value, found by one lookup.
    pub(crate) fn value_slot_and_value<T: 'static>(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>, &mut T) {
        let (slot, record_index) = self.active_value_slot(kind, init);
        (
            slot,
            record_index,
            self.table.value_at_mut_known(slot, record_index),
        )
    }

    // The remembered value that `init` names.
    pub(crate) fn remember_value<T: 'static>(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> Owned<T> {
        let (slot, record_index) = self.active_value_slot(kind, init);
        self.table.owned_at::<T>(slot, record_index)
    }

    // The lookup of every remember and value read: a copy for each value type
    // holds only the typed slab/downcast read.
    #[inline]
    fn active_value_slot(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>) {
        let (slot, record_index) = self.value_slot_with_kind_dyn(kind, init);
        #[cfg(any(test, debug_assertions))]
        debug_assert!(
            self.table
                .payload_anchor_active_location(slot.anchor())
                .is_some(),
            "a value slot read must name an active payload anchor"
        );
        (slot, record_index)
    }

    /// The value slot at the cursor, and the index of its payload record
    /// when it has one.
    #[inline(never)]
    pub(crate) fn value_slot_with_kind_dyn(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>) {
        init.mix_source(self.state.branch_fold());
        // The payload at the open group's cursor when it is the one `init`
        // names, as a pass that composes the same content again finds it:
        // the open group is where its frame says, and the cursor lies within
        // its payloads. This is what the general path below does in that
        // case, reading each record once.
        if let Some(frame) = self.state.group_stack.last_mut()
            && let Some(group) = self.table.groups.get_mut(frame.group_index)
            && group.anchor == frame.group_anchor
        {
            let cursor = frame.payload_cursor;
            let len = group.payload_len as usize;
            if cursor < len {
                let record_index = group.payload_start as usize + cursor;
                let storage_id = self.table.storage_id();
                if let Some(payload) = self.table.payloads.get_mut(record_index)
                    && init.matches(payload)
                {
                    payload.set_kind(kind);
                    let anchor = payload.anchor();
                    frame.advance_payload_cursor();
                    return (
                        ValueSlotId::new_for_table(anchor, storage_id),
                        Some(record_index),
                    );
                }
            } else if cursor == len
                && len < u32::MAX as usize
                && self.table.payload_anchors.can_allocate()
            {
                let record_index = self.table.payloads.raw_len();
                let at_end = (len == 0 && record_index < u32::MAX as usize)
                    || group.payload_start as usize + len == record_index;
                if at_end {
                    let value = init.make_value(self.table.payloads.slabs_mut());
                    if let Some(anchor) = self
                        .table
                        .payload_anchors
                        .try_allocate_active(frame.group_anchor, len)
                    {
                        self.table.payloads.push_at_end(PayloadRecord::new(
                            anchor,
                            init.payload_type,
                            init.source,
                            kind,
                            value,
                        ));
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "record_index and len are bounded below u32::MAX above"
                        )]
                        {
                            if len == 0 {
                                group.payload_start = record_index as u32;
                            }
                            group.payload_len = (len as u32) + 1;
                        }
                        frame.advance_payload_cursor();
                        return (
                            ValueSlotId::new_for_table(anchor, self.table.storage_id()),
                            Some(record_index),
                        );
                    }
                }
            }
        }
        let Some((group_anchor, group_index, payload_cursor)) = self.live_value_slot_frame() else {
            return (self.recover_value_slot_with_kind(kind, init), None);
        };
        self.value_slot_in_group(group_anchor, group_index, payload_cursor, kind, init)
    }

    /// The top frame's group, its index and payload cursor, after dropping
    /// frames whose group no longer resolves.
    fn live_value_slot_frame(&mut self) -> Option<(crate::AnchorId, usize, usize)> {
        loop {
            let frame = self.state.group_stack.last()?;
            let (group_anchor, payload_cursor) = (frame.group_anchor, frame.payload_cursor);
            if let Some(group_index) = self.table.open_group_index(group_anchor, frame.group_index)
            {
                return Some((group_anchor, group_index, payload_cursor));
            }
            log::error!(
                "slot writer discarded stale value-slot group frame for anchor {group_anchor:?}"
            );
            self.table.flush_pending_ancestor_spans(self.state);
            self.settle_insert_run();
            self.state.pop_group_frame()?;
        }
    }

    fn value_slot_in_group(
        &mut self,
        group_anchor: crate::AnchorId,
        group_index: usize,
        payload_cursor: usize,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>) {
        let (slot, record_index) = self.table.use_value_payload_at_cursor(
            group_anchor,
            group_index,
            payload_cursor,
            kind,
            init,
        );
        if slot.anchor() == PayloadAnchor::INVALID {
            log::error!(
                "slot writer returned an invalid value slot after payload allocation failed"
            );
            return (slot, None);
        }
        if let Some(frame) = self.state.group_stack.last_mut() {
            frame.advance_payload_cursor();
        } else {
            log::error!("slot writer value-slot group frame disappeared before cursor advance");
        }
        (slot, record_index)
    }

    fn recover_value_slot_with_kind(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> ValueSlotId {
        log::error!(
            "slot writer value slot requested with an empty group stack; recording recovery group"
        );
        // A frame whose anchor no longer resolves may come from a wrong index:
        // settle any parked tail and rewrite them all before inserting more.
        self.settle_insert_run();
        self.table.rewrite_group_indexes();
        let key = self.reserve_group_key(GroupKeySeed::unkeyed(RECOVERY_VALUE_SLOT_STATIC_KEY));
        self.begin_group(key, None, None);
        let slot = match self.live_value_slot_frame() {
            Some((group_anchor, group_index, payload_cursor)) => {
                self.value_slot_in_group(group_anchor, group_index, payload_cursor, kind, init)
                    .0
            }
            None => {
                log::error!("slot writer could not open a recovery group for a value slot");
                ValueSlotId::new_for_table(PayloadAnchor::INVALID, self.table.storage_id())
            }
        };
        let result = self.finish_group_body();
        if !result.detached_children.is_empty()
            || !result.direct_nodes.is_empty()
            || !result.root_nodes.is_empty()
        {
            log::error!("slot writer recovery value group produced unexpected detached content");
        }
        self.end_group();
        slot
    }

    pub(crate) fn remember<T: 'static>(
        &mut self,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> Owned<T> {
        self.remember_with_kind(PayloadKind::Remember, source, init)
    }

    pub(crate) fn remember_effect<T: Default + 'static>(&mut self, source: Key) -> Owned<T> {
        let mut made = false;
        let mut make = move |slabs: &mut PayloadSlabs| -> PayloadValue {
            assert!(!made, "payload init must run at most once");
            made = true;
            slabs.insert_owned(Owned::new(T::default()).into_any_rc())
        };
        let mut init = PayloadInit::new_effect::<T>(source, &mut make);
        self.remember_value(PayloadKind::Effect, &mut init)
    }

    pub(crate) fn remember_with_kind<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> Owned<T> {
        let mut make = payload_make_owned(init);
        self.remember_value(kind, &mut PayloadInit::new::<Owned<T>>(source, &mut make))
    }
}
