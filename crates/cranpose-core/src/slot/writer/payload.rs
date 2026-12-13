use super::super::{
    GroupKeySeed, PayloadAnchor, PayloadInit, PayloadKind, PayloadRecord, SlotWriteSession,
    ValueSlotId,
};
use crate::{Key, Owned};

const RECOVERY_VALUE_SLOT_STATIC_KEY: Key = Key(u64::MAX);

impl SlotWriteSession<'_> {
    pub(in crate::slot) fn flush_payload_location_refreshes(&mut self) {
        self.table.flush_payload_location_refreshes(self.state);
        #[cfg(any(test, debug_assertions))]
        self.state
            .debug_assert_no_pending_payload_location_refreshes("payload location flush");
    }

    #[cfg(test)]
    pub(crate) fn value_slot_with_kind<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> ValueSlotId {
        self.located_value_slot(kind, source, init).0
    }

    // The generic reads below are inlined into the composer's accessor at
    // each call site: a copy of their own per call site only passes the
    // arguments on to the non-generic lookups.

    /// The value slot at the cursor, its payload record's index and its
    /// value, found by one lookup.
    #[inline(always)]
    pub(crate) fn value_slot_and_value<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> (ValueSlotId, Option<usize>, &mut T) {
        PayloadInit::with(source, init, |init| {
            let (slot, record_index, payload) = self.value_record_with_kind_dyn(kind, init);
            (slot, record_index, payload.value_mut())
        })
    }

    /// The value slot at the cursor and the index of its payload record when
    /// it has one.
    #[inline(always)]
    pub(crate) fn located_value_slot<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> (ValueSlotId, Option<usize>) {
        PayloadInit::with(source, init, |init| {
            self.value_slot_with_kind_dyn(kind, init)
        })
    }

    // The lookup of every remember and value read: a copy for each value type
    // holds only the downcast.
    #[inline(never)]
    fn value_record_with_kind_dyn(
        &mut self,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>, &mut PayloadRecord) {
        let (slot, record_index) = self.value_slot_with_kind_dyn(kind, init);
        #[cfg(any(test, debug_assertions))]
        debug_assert!(
            self.table
                .payload_anchor_active_location(slot.anchor())
                .is_some(),
            "a value slot read must name an active payload anchor"
        );
        (
            slot,
            record_index,
            self.table.value_record_mut(slot, record_index),
        )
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
        if let Some(reused) = self.reuse_value_slot_at_cursor(kind, init) {
            return reused;
        }
        let Some((group_anchor, group_index, payload_cursor)) = self.live_value_slot_frame() else {
            return (self.recover_value_slot_with_kind(kind, init), None);
        };
        self.value_slot_in_group(group_anchor, group_index, payload_cursor, kind, init)
    }

    /// The value slot at the open group's payload cursor when the payload
    /// there is the one `init` names, as a pass that composes the same
    /// content again finds it: the open group is where its frame says, and
    /// the cursor lies within its payloads. This is what the general path
    /// does in that case, reading each record once. `None` leaves the
    /// general path to handle the rest.
    #[inline(always)]
    fn reuse_value_slot_at_cursor(
        &mut self,
        kind: PayloadKind,
        init: &PayloadInit<'_>,
    ) -> Option<(ValueSlotId, Option<usize>)> {
        let frame = self.state.group_stack.last_mut()?;
        let group = self.table.groups.get(frame.group_index)?;
        if group.anchor != frame.group_anchor || frame.payload_cursor >= group.payload_len as usize
        {
            return None;
        }
        let record_index = group.payload_start as usize + frame.payload_cursor;
        let storage_id = self.table.storage_id();
        let payload = self.table.payloads.get_mut(record_index)?;
        if !init.matches(payload) {
            return None;
        }
        payload.kind = kind;
        let anchor = payload.anchor;
        frame.advance_payload_cursor();
        Some((
            ValueSlotId::new_for_table(anchor, storage_id),
            Some(record_index),
        ))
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
            self.table.settle_insert_run();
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
        let (slot, record_index, location_refresh) = self.table.use_value_payload_at_cursor(
            group_anchor,
            group_index,
            payload_cursor,
            kind,
            init,
        );
        if let Some(location_refresh) = location_refresh {
            self.state
                .note_payload_location_refresh(location_refresh.owner, location_refresh.start);
        }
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
        // rewrite them all from the groups before inserting more.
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
        let mut make = move || -> Box<dyn std::any::Any> {
            assert!(!made, "payload init must run at most once");
            made = true;
            Box::new(Owned::new(T::default()))
        };
        let mut init = PayloadInit::new_effect::<T>(source, &mut make);
        let (_, _, payload) = self.value_record_with_kind_dyn(PayloadKind::Effect, &mut init);
        payload.value_mut::<Owned<T>>().clone()
    }

    #[inline(always)]
    pub(crate) fn remember_with_kind<T: 'static>(
        &mut self,
        kind: PayloadKind,
        source: Key,
        init: impl FnOnce() -> T,
    ) -> Owned<T> {
        let init = || {
            let (value, states) = crate::runtime::collecting_states(init);
            Owned::with_states(value, states)
        };
        PayloadInit::with(source, init, |init| {
            let (_, _, payload) = self.value_record_with_kind_dyn(kind, init);
            payload.value_mut::<Owned<T>>().clone()
        })
    }
}
