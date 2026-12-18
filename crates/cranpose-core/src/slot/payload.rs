use super::{
    GroupPayloadRange, GroupRange, GroupRecord, PayloadAnchor, PayloadKind, PayloadRange,
    PayloadRecord, PayloadSlabs, PayloadType, PayloadValue, SlotTable, SlotWriteSessionState,
    ValueSlotId,
    segments::{
        PayloadSegment, SegmentItems, extract_subtree_segment, group_segment_len,
        group_segment_len_checked, group_segment_range_checked, group_segment_start,
        group_segment_subrange_at, insert_group_segment_item,
        move_subtree_segment_to_earlier_group, remove_group_segment_range, restore_subtree_segment,
    },
};
use crate::{AnchorId, retention::RetentionManager};

#[derive(Clone, Copy)]
pub(in crate::slot) struct PayloadLocationRefresh {
    pub(in crate::slot) owner: AnchorId,
    pub(in crate::slot) start: usize,
}

pub(crate) struct PayloadInit<'a> {
    payload_type: &'static PayloadType,
    source: crate::Key,
    make: &'a mut dyn FnMut(&mut PayloadSlabs) -> PayloadValue,
}

impl<'a> PayloadInit<'a> {
    pub(crate) fn new<T: 'static>(
        source: crate::Key,
        make: &'a mut dyn FnMut(&mut PayloadSlabs) -> PayloadValue,
    ) -> Self {
        Self {
            payload_type: PayloadType::of::<T>(),
            source,
            make,
        }
    }

    pub(in crate::slot) fn new_effect<T: Default + 'static>(
        source: crate::Key,
        make: &'a mut dyn FnMut(&mut PayloadSlabs) -> PayloadValue,
    ) -> Self {
        Self {
            payload_type: PayloadType::effect::<T>(),
            source,
            make,
        }
    }

    #[cfg(test)]
    pub(in crate::slot) fn payload_type(&self) -> &'static PayloadType {
        self.payload_type
    }

    #[cfg(test)]
    pub(in crate::slot) fn source(&self) -> crate::Key {
        self.source
    }

    pub(in crate::slot) fn matches(&self, payload: &PayloadRecord) -> bool {
        payload.payload_type.type_id == self.payload_type.type_id && payload.source == self.source
    }

    pub(in crate::slot) fn mix_source(&mut self, fold: crate::Key) {
        if fold != super::BRANCH_PATH_ROOT {
            self.source = super::branch_folds::mix_fold(fold, self.source);
        }
    }

    pub(in crate::slot) fn make_value(&mut self, slabs: &mut PayloadSlabs) -> PayloadValue {
        (self.make)(slabs)
    }
}

// Boxes a payload value made once from `init`.
pub(crate) fn payload_make<T: 'static>(
    init: impl FnOnce() -> T,
) -> impl FnMut(&mut PayloadSlabs) -> PayloadValue {
    let mut init = Some(init);
    move |_slabs| {
        let Some(init) = init.take() else {
            payload_init_reused();
        };
        PayloadValue::boxed(Box::new(init()))
    }
}

// Stores an `Owned<T>` payload directly as `Rc<dyn Any>` in the non-generic
// owned pool, avoiding an outer `Box<Owned<T>>` allocation.
pub(crate) fn payload_make_owned<T: 'static>(
    init: impl FnOnce() -> T,
) -> impl FnMut(&mut PayloadSlabs) -> PayloadValue {
    let mut init = Some(init);
    move |slabs| {
        let Some(init) = init.take() else {
            payload_init_reused();
        };
        slabs.insert_owned(crate::Owned::collecting(init).into_any_rc())
    }
}

#[cold]
#[inline(never)]
fn payload_init_reused() -> ! {
    panic!("payload init must run at most once")
}

impl SlotTable {
    fn group_payload_start_at(&self, group_index: usize) -> usize {
        group_segment_start::<PayloadSegment>(&self.groups, group_index)
    }

    pub(super) fn group_payload_len_at(&self, group_index: usize) -> usize {
        group_segment_len::<PayloadSegment>(&self.groups, &self.group_side, group_index)
    }

    fn group_payload_range_checked_at(&self, group_index: usize) -> Option<PayloadRange> {
        group_segment_range_checked::<PayloadSegment>(
            &self.groups,
            &self.group_side,
            self.payloads.len(),
            group_index,
        )
    }

    fn group_payload_len_checked_at(&self, group_index: usize, operation: &'static str) -> usize {
        group_segment_len_checked::<PayloadSegment>(
            &self.groups,
            &self.group_side,
            self.payloads.len(),
            group_index,
            operation,
        )
    }

    pub(in crate::slot) fn group_payload_subrange_at(
        &self,
        group_index: usize,
        start: usize,
        end: usize,
    ) -> GroupPayloadRange {
        GroupPayloadRange::from_range(
            group_segment_subrange_at::<PayloadSegment>(
                &self.groups,
                &self.group_side,
                self.payloads.len(),
                group_index,
                start,
                end,
            ),
            start,
        )
    }

    fn insert_group_payload(
        &mut self,
        group_index: usize,
        payload_index: usize,
        payload: PayloadRecord,
    ) {
        self.note_run_insert();
        self.record_segment_range_update_from(group_index);
        insert_group_segment_item::<PayloadSegment, _>(
            &mut self.groups,
            &mut self.group_side,
            &mut self.payloads,
            group_index,
            payload_index,
            payload,
        );
    }

    fn remove_group_payload_range(
        &mut self,
        payload_range: GroupPayloadRange,
    ) -> Vec<PayloadRecord> {
        if !payload_range.is_empty() {
            self.record_segment_range_update_from(payload_range.group_index());
        }
        remove_group_segment_range::<PayloadSegment, _>(
            &mut self.groups,
            &mut self.group_side,
            &mut self.payloads,
            payload_range.into_inner(),
        )
    }

    fn extract_payload_segment_for_groups<G: AsRef<GroupRecord> + AsMut<GroupRecord>>(
        &mut self,
        removed_group_index: usize,
        removed_groups: &mut [G],
    ) -> Vec<PayloadRecord> {
        if removed_groups
            .iter()
            .any(|group| group.as_ref().payload_len > 0)
        {
            let active_span = self.groups.len().saturating_sub(removed_group_index);
            self.record_segment_range_update_span(active_span + removed_groups.len());
        }
        extract_subtree_segment::<PayloadSegment, _, _, _>(
            &mut self.groups,
            &self.group_side,
            &mut self.payloads,
            removed_group_index,
            removed_groups,
        )
    }

    fn restore_payload_segment_for_groups<G: AsMut<GroupRecord>>(
        &mut self,
        insert_group_index: usize,
        groups: &mut [G],
        payloads: Vec<PayloadRecord>,
    ) {
        if !payloads.is_empty() {
            let active_span = self.groups.len().saturating_sub(insert_group_index);
            self.record_segment_range_update_span(active_span + groups.len());
        }
        restore_subtree_segment::<PayloadSegment, _, _>(
            &mut self.groups,
            &mut self.payloads,
            insert_group_index,
            groups,
            payloads,
        );
    }

    pub(super) fn allocate_payload_anchor(&mut self) -> Option<PayloadAnchor> {
        self.payload_anchors.try_allocate()
    }

    pub(in crate::slot) fn group_payload_records_at(
        &self,
        group_index: usize,
    ) -> impl Iterator<Item = &PayloadRecord> + '_ {
        let Some(range) = self.group_payload_range_checked_at(group_index) else {
            log::error!(
                "slot table ignored payload record read for corrupt payload segment at group index {group_index}"
            );
            return self.payloads.range(0..0);
        };
        self.payloads.range(range.as_range())
    }

    #[cfg(test)]
    pub(super) fn payload_anchor_at(
        &self,
        group_index: usize,
        payload_index: usize,
    ) -> PayloadAnchor {
        self.group_payload_record_at(group_index, payload_index)
            .map_or(PayloadAnchor::INVALID, PayloadRecord::anchor)
    }

    fn find_matching_payload_from(
        &self,
        group_index: usize,
        from_index: usize,
        payload_len: usize,
        init: &PayloadInit<'_>,
    ) -> Option<usize> {
        let start = self.group_payload_start_at(group_index);
        self.payloads
            .range(start + from_index..start + payload_len)
            .position(|payload| init.matches(payload))
            .map(|offset| from_index + offset)
    }

    fn rotate_payload_record_to_cursor(
        &mut self,
        group_index: usize,
        found_index: usize,
        cursor_index: usize,
    ) {
        let start = self.group_payload_start_at(group_index);
        self.payloads
            .rotate_items_right(start + cursor_index..start + found_index + 1, 1);
    }

    fn group_payload_absolute_index(
        &self,
        group_index: usize,
        payload_index: usize,
    ) -> Option<usize> {
        let range = self.group_payload_range_checked_at(group_index)?;
        (payload_index < range.len()).then(|| range.start() + payload_index)
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn group_payload_record_at(
        &self,
        group_index: usize,
        payload_index: usize,
    ) -> Option<&PayloadRecord> {
        self.payloads
            .get(self.group_payload_absolute_index(group_index, payload_index)?)
    }

    #[cfg(test)]
    pub(in crate::slot) fn group_payload_record_at_mut(
        &mut self,
        group_index: usize,
        payload_index: usize,
    ) -> Option<&mut PayloadRecord> {
        let index = self.group_payload_absolute_index(group_index, payload_index)?;
        self.payloads.get_mut(index)
    }

    /// The anchor and record index of the payload at `payload_index` when it
    /// matches `init`.
    fn reuse_payload_at(
        &mut self,
        group_index: usize,
        payload_index: usize,
        kind: PayloadKind,
        init: &PayloadInit<'_>,
    ) -> Option<(PayloadAnchor, usize)> {
        let record_index = self.group_payload_absolute_index(group_index, payload_index)?;
        let payload = self.payloads.get_mut(record_index)?;
        if !init.matches(payload) {
            return None;
        }
        payload.set_kind(kind);
        Some((payload.anchor(), record_index))
    }

    pub(in crate::slot) fn total_payload_count(&self) -> usize {
        self.payloads.len()
    }

    fn insert_value_payload_internal(
        &mut self,
        owner: AnchorId,
        owner_index: usize,
        insert_index: usize,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
        refresh_index: bool,
    ) -> Option<PayloadAnchor> {
        let Some(anchor) = self.allocate_payload_anchor() else {
            log::error!(
                "slot table rejected value payload insertion because payload anchor ids are exhausted"
            );
            return None;
        };
        let value = init.make_value(self.payloads.slabs_mut());
        self.insert_group_payload(
            owner_index,
            insert_index,
            PayloadRecord::new(anchor, init.payload_type, init.source, kind, value),
        );
        if refresh_index {
            self.refresh_group_payload_anchor_locations(owner, insert_index);
        } else {
            self.set_group_payload_anchor_active_location(owner, insert_index);
        }
        Some(anchor)
    }

    #[cfg(test)]
    pub(super) fn insert_value_payload<T: 'static>(
        &mut self,
        owner: AnchorId,
        insert_index: usize,
        kind: PayloadKind,
        value: T,
    ) -> PayloadAnchor {
        let source = super::BRANCH_PATH_ROOT;
        let owner_index = self
            .active_group_index(owner)
            .expect("test payload owner should resolve");
        let mut make = payload_make(|| value);
        let mut init = PayloadInit::new::<T>(source, &mut make);
        self.insert_value_payload_internal(owner, owner_index, insert_index, kind, &mut init, true)
            .unwrap_or(PayloadAnchor::INVALID)
    }

    #[cfg(test)]
    pub(super) fn replace_payload_value<T: 'static>(
        &mut self,
        group_index: usize,
        payload_index: usize,
        kind: PayloadKind,
        value: T,
    ) -> Box<dyn std::any::Any> {
        let source = super::BRANCH_PATH_ROOT;
        let mut make = payload_make(|| value);
        let mut init = PayloadInit::new::<T>(source, &mut make);
        let index = self
            .group_payload_absolute_index(group_index, payload_index)
            .expect("test payload index should resolve");
        self.payloads.replace_record_value(index, kind, &mut init)
    }

    pub(super) fn use_value_payload_at_cursor(
        &mut self,
        owner: AnchorId,
        group_index: usize,
        payload_index: usize,
        kind: PayloadKind,
        init: &mut PayloadInit<'_>,
    ) -> (ValueSlotId, Option<usize>, Option<PayloadLocationRefresh>) {
        let payload_len = self.group_payload_len_checked_at(group_index, "value payload cursor");
        let payload_index = if payload_index > payload_len {
            log::error!(
                "slot table clamped payload cursor {payload_index} to payload length {payload_len} for owner {owner:?}"
            );
            payload_len
        } else {
            payload_index
        };
        let mut location_refresh = None;

        let anchor = if payload_index < payload_len {
            if let Some((anchor, record_index)) =
                self.reuse_payload_at(group_index, payload_index, kind, init)
            {
                return (
                    ValueSlotId::new_for_table(anchor, self.storage_id()),
                    Some(record_index),
                    None,
                );
            } else if let Some(found) =
                self.find_matching_payload_from(group_index, payload_index + 1, payload_len, init)
            {
                self.rotate_payload_record_to_cursor(group_index, found, payload_index);
                self.refresh_group_payload_anchor_locations(owner, payload_index);
                self.reuse_payload_at(group_index, payload_index, kind, init)
                    .map_or(PayloadAnchor::INVALID, |(anchor, _)| anchor)
            } else {
                match self.insert_value_payload_internal(
                    owner,
                    group_index,
                    payload_index,
                    kind,
                    init,
                    false,
                ) {
                    Some(anchor) => {
                        self.refresh_group_payload_anchor_locations(owner, payload_index);
                        anchor
                    }
                    None => PayloadAnchor::INVALID,
                }
            }
        } else {
            let Some(anchor) = self.insert_value_payload_internal(
                owner,
                group_index,
                payload_index,
                kind,
                init,
                false,
            ) else {
                return (
                    ValueSlotId::new_for_table(PayloadAnchor::INVALID, self.storage_id()),
                    None,
                    None,
                );
            };
            location_refresh = Some(PayloadLocationRefresh {
                owner,
                start: payload_index,
            });
            anchor
        };

        (
            ValueSlotId::new_for_table(anchor, self.storage_id()),
            self.group_payload_absolute_index(group_index, payload_index),
            location_refresh,
        )
    }

    fn set_group_payload_anchor_active_location(&mut self, owner: AnchorId, index: usize) {
        let Some(group_index) = self.active_group_index(owner) else {
            log::error!(
                "slot table ignored payload-location activation for stale owner anchor {owner:?}"
            );
            return;
        };
        let Some(range) = self.group_payload_range_checked_at(group_index) else {
            log::error!(
                "slot table ignored payload-location activation for corrupt payload segment at group index {group_index}"
            );
            return;
        };
        let Some(payload_index) = range.start().checked_add(index) else {
            log::error!(
                "slot table ignored payload-location activation for overflowing payload index {index} in group index {group_index}"
            );
            return;
        };
        let Some(payload_record) = self.payloads.get(payload_index) else {
            log::error!(
                "slot table ignored payload-location activation for missing payload index {index} in group index {group_index}"
            );
            return;
        };
        let payload_anchor = payload_record.anchor();
        self.payload_anchors
            .set_active(payload_anchor, owner, index);
    }

    pub(in crate::slot) fn refresh_group_payload_anchor_locations(
        &mut self,
        owner: AnchorId,
        start: usize,
    ) {
        let Some(group_index) = self.active_group_index(owner) else {
            log::error!(
                "slot table ignored payload-location refresh for stale owner anchor {owner:?}"
            );
            return;
        };
        let Some(range) = self.group_payload_range_checked_at(group_index) else {
            log::error!(
                "slot table ignored payload-location refresh for corrupt payload segment at group index {group_index}"
            );
            return;
        };
        let payload_span = range.len().saturating_sub(start);
        if payload_span == 0 {
            return;
        }
        for (offset, payload) in self
            .payloads
            .range(range.start() + start..range.as_range().end)
            .enumerate()
        {
            self.payload_anchors
                .set_active(payload.anchor(), owner, start + offset);
        }
        self.diagnostics
            .record_payload_location_refresh(payload_span);
    }

    pub(in crate::slot) fn flush_payload_location_refreshes(
        &mut self,
        state: &mut SlotWriteSessionState,
    ) {
        if !state.has_pending_payload_location_refreshes() {
            return;
        }
        for (owner, start) in state.drain_payload_location_refreshes() {
            self.refresh_group_payload_anchor_locations(owner, start);
        }
        #[cfg(any(test, debug_assertions))]
        state.debug_assert_no_pending_payload_location_refreshes("slot table payload flush");
    }

    pub(super) fn refresh_payload_locations_for_group_range(&mut self, group_range: GroupRange) {
        let group_span = group_range.len();
        let mut payload_span = 0usize;
        for group_index in group_range.as_range() {
            let Some(group) = self.groups.get(group_index) else {
                log::error!(
                    "slot table ignored payload-location range refresh for missing group index {group_index}"
                );
                continue;
            };
            let owner = group.anchor;
            let Some(range) = self.group_payload_range_checked_at(group_index) else {
                log::error!(
                    "slot table ignored payload-location range refresh for corrupt payload segment at group index {group_index}"
                );
                continue;
            };
            payload_span += range.len();
            for (index, payload) in self.payloads.range(range.as_range()).enumerate() {
                self.payload_anchors
                    .set_active(payload.anchor(), owner, index);
            }
        }
        self.diagnostics
            .record_payload_location_range_refresh(group_span, payload_span);
    }

    pub(super) fn remove_payload_range(
        &mut self,
        owner: AnchorId,
        payload_range: GroupPayloadRange,
    ) -> Vec<PayloadRecord> {
        let Some(owner_index) = self.active_group_index(owner) else {
            log::error!("slot table ignored payload removal for stale owner anchor {owner:?}");
            return Vec::new();
        };
        if payload_range.group_index() != owner_index {
            log::error!(
                "slot table ignored payload removal for owner {owner:?}: range group index {} does not match owner group index {owner_index}",
                payload_range.group_index()
            );
            return Vec::new();
        }
        if payload_range.is_empty() {
            return Vec::new();
        }
        let Some(current_range) = self.group_payload_range_checked_at(owner_index) else {
            log::error!(
                "slot table ignored payload removal for corrupt payload segment at group index {owner_index}"
            );
            return Vec::new();
        };
        let requested_range = payload_range.into_inner().as_range();
        let current_range = current_range.as_range();
        if requested_range.start < current_range.start || requested_range.end > current_range.end {
            log::error!(
                "slot table ignored payload removal for owner {owner:?}: requested range {requested_range:?} is outside current group payload range {current_range:?}"
            );
            return Vec::new();
        }
        let start_offset = payload_range.start_offset();
        let removed = self.remove_group_payload_range(payload_range);
        self.invalidate_payload_anchors(&removed);
        self.refresh_group_payload_anchor_locations(owner, start_offset);
        removed
    }

    pub(super) fn remove_payload_tail_at_cursor(
        &mut self,
        owner: AnchorId,
        payload_cursor: usize,
    ) -> Vec<PayloadRecord> {
        let Some(owner_index) = self.active_group_index(owner) else {
            log::error!("slot table ignored payload-tail removal for stale owner anchor {owner:?}");
            return Vec::new();
        };
        let payload_len = self.group_payload_len_checked_at(owner_index, "payload tail cleanup");
        if payload_cursor >= payload_len {
            return Vec::new();
        }

        let payload_range =
            self.group_payload_subrange_at(owner_index, payload_cursor, payload_len);
        self.remove_payload_range(owner, payload_range)
    }

    fn extract_payloads_for_groups<G: AsRef<GroupRecord> + AsMut<GroupRecord>>(
        &mut self,
        removed_group_index: usize,
        removed_groups: &mut [G],
        clear_locations: bool,
    ) -> Vec<PayloadRecord> {
        let removed = self.extract_payload_segment_for_groups(removed_group_index, removed_groups);
        if clear_locations {
            self.mark_payload_anchors_detached(&removed);
        }
        removed
    }

    pub(super) fn detach_payloads_for_groups<G: AsRef<GroupRecord> + AsMut<GroupRecord>>(
        &mut self,
        removed_group_index: usize,
        removed_groups: &mut [G],
    ) -> Vec<PayloadRecord> {
        self.extract_payloads_for_groups(removed_group_index, removed_groups, true)
    }

    pub(super) fn move_payloads_to_earlier_group(
        &mut self,
        insert_group_index: usize,
        moving_group_index: usize,
        moving_group_len: usize,
    ) -> usize {
        let moved_payload_count = move_subtree_segment_to_earlier_group::<PayloadSegment, _>(
            &mut self.groups,
            &self.group_side,
            &mut self.payloads,
            insert_group_index,
            moving_group_index,
            moving_group_len,
        );
        if moved_payload_count > 0 {
            self.record_segment_range_update_span(
                moving_group_index + moving_group_len - insert_group_index,
            );
        }
        moved_payload_count
    }

    pub(super) fn restore_payloads_for_groups<G: AsMut<GroupRecord>>(
        &mut self,
        insert_group_index: usize,
        groups: &mut [G],
        payloads: Vec<PayloadRecord>,
    ) {
        self.restore_payload_segment_for_groups(insert_group_index, groups, payloads);
    }

    pub(crate) fn compact_payload_anchor_registry_storage(
        &mut self,
        retention: Option<&mut RetentionManager>,
    ) {
        let retained_payload_count = retention.as_ref().map_or(0, |retention| {
            retention
                .subtrees()
                .map(|subtree| subtree.payloads.len())
                .sum::<usize>()
        });
        let total_payload_count = self.payloads.len() + retained_payload_count;
        if total_payload_count == 0 {
            self.payload_anchors.shrink_to_fit();
            return;
        }

        let max_payload_anchor = self
            .payloads
            .iter()
            .map(|payload| payload.anchor().id())
            .chain(
                retention
                    .as_ref()
                    .into_iter()
                    .flat_map(|retention| retention.subtrees())
                    .flat_map(|subtree| {
                        subtree.payloads.iter().map(|payload| payload.anchor().id())
                    }),
            )
            .max()
            .unwrap_or(0);
        let sparse_payload_anchor_ids = max_payload_anchor > total_payload_count.max(256) * 4;
        let sparse_capacity = self.payload_anchors.capacity() > total_payload_count.max(256) * 8;
        if !sparse_payload_anchor_ids && !sparse_capacity {
            return;
        }

        self.payload_anchors.shrink_to_fit();
        self.refresh_payload_locations_for_group_range(GroupRange::new(0, self.groups.len()));
    }
}
