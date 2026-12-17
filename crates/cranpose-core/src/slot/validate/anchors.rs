use super::{
    super::{AnchorState, GroupKey, GroupRecord, SlotTable},
    SlotInvariantError,
};
use crate::{AnchorId, collections::map::HashSet};

pub(super) fn validate_active_group_anchor(
    table: &SlotTable,
    group_index: usize,
    group: &GroupRecord,
) -> Result<(), SlotInvariantError> {
    match table.anchors.state(group.anchor) {
        Some(AnchorState::Active(stored))
            if table.resolve_group_index(stored as usize, group.anchor) == Some(group_index) =>
        {
            Ok(())
        }
        actual => Err(SlotInvariantError::AnchorMismatch {
            anchor: group.anchor,
            expected: group_index,
            actual,
        }),
    }
}

pub(super) fn validate_active_group_anchor_count(
    table: &SlotTable,
) -> Result<(), SlotInvariantError> {
    if table.anchors.active_len() == table.groups.len() {
        return Ok(());
    }

    Err(SlotInvariantError::GroupAnchorCountMismatch {
        expected: table.groups.len(),
        actual: table.anchors.active_len(),
    })
}

pub(super) fn validate_anchor_registry_integrity(
    table: &SlotTable,
) -> Result<(), SlotInvariantError> {
    table.anchors.validate_integrity()
}

pub(super) fn validate_active_group_anchor_entries(
    table: &SlotTable,
) -> Result<(), SlotInvariantError> {
    for (anchor, stored) in table.anchors.active_entries() {
        let group_index = table.resolve_group_index(stored, anchor).unwrap_or(stored);
        let actual = table.groups.get(group_index).map(|group| group.anchor);
        if actual == Some(anchor) {
            continue;
        }
        return Err(SlotInvariantError::AnchorTargetMismatch {
            anchor,
            expected_group_index: group_index,
            actual,
        });
    }

    Ok(())
}

pub(super) fn validate_detached_anchor_set<G: AsRef<GroupRecord>>(
    root_key: GroupKey,
    groups: &[G],
) -> Result<(), SlotInvariantError> {
    let mut anchor_set: HashSet<AnchorId> = HashSet::default();
    for anchor in groups.iter().map(|group| group.as_ref().anchor) {
        if !anchor_set.insert(anchor) {
            return Err(SlotInvariantError::DetachedDuplicateAnchor { root_key, anchor });
        }
    }

    Ok(())
}
