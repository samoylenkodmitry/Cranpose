#[cfg(any(test, debug_assertions))]
use super::AnchorState;
use super::{
    ActiveGroupId, BRANCH_PATH_ROOT, ChildCursor, DirectChildRange, GroupKey, MOVABLE_STATIC_KEY,
    NodeRecord, SlotTable, SubtreeRange,
};
use crate::{AnchorId, Key, RecomposeScope, collections::map::HashMap};

const GROUP_DEPTH_MASK: u16 = 0x7fff;
const GROUP_HAS_EXPLICIT_KEY_BIT: u16 = 1 << 15;
pub(in crate::slot) const MAX_GROUP_DEPTH: u32 = GROUP_DEPTH_MASK as u32;
pub(in crate::slot) const LARGE_NODE_LEN_SENTINEL: u16 = u16::MAX;

#[derive(Clone)]
pub(super) struct GroupRecord {
    pub(super) static_key: Key,
    pub(super) parent_anchor: AnchorId,
    pub(super) anchor: AnchorId,
    pub(super) scope: Option<RecomposeScope>,
    pub(super) ordinal: u32,
    pub(super) subtree_len: u32,
    pub(super) payload_start: u32,
    pub(super) payload_len: u32,
    pub(super) node_start: u32,
    pub(super) subtree_node_count: u32,
    pub(super) generation: u32,
    // Lower 15 bits hold depth (0..=32767); bit 15 marks an explicit key entry
    // in `GroupSideData::explicit_keys`.
    pub(in crate::slot) depth_and_flags: u16,
    // Inline direct node count (`LARGE_NODE_LEN_SENTINEL` spills exact count to
    // `GroupSideData::large_node_lens`).
    pub(super) node_len_inline: u16,
}

const _: () = assert!(
    size_of::<GroupRecord>() <= 64,
    "GroupRecord stays at most 64 B"
);

impl GroupRecord {
    #[inline]
    pub(in crate::slot) fn pack_depth(depth: u32) -> u16 {
        assert!(
            depth <= MAX_GROUP_DEPTH,
            "group depth {depth} exceeds MAX_GROUP_DEPTH ({MAX_GROUP_DEPTH})"
        );
        u16::try_from(depth).expect("MAX_GROUP_DEPTH fits in u16")
    }

    #[inline]
    pub(in crate::slot) fn depth(&self) -> u32 {
        u32::from(self.depth_and_flags & GROUP_DEPTH_MASK)
    }

    #[inline]
    pub(in crate::slot) fn set_depth(&mut self, depth: u32) {
        let flags = self.depth_and_flags & GROUP_HAS_EXPLICIT_KEY_BIT;
        self.depth_and_flags = flags | Self::pack_depth(depth);
    }

    #[inline]
    pub(in crate::slot) fn checked_next_depth(&self) -> Option<u32> {
        let next = self.depth().checked_add(1)?;
        (next <= MAX_GROUP_DEPTH).then_some(next)
    }

    #[inline]
    pub(in crate::slot) fn has_explicit_key(&self) -> bool {
        (self.depth_and_flags & GROUP_HAS_EXPLICIT_KEY_BIT) != 0
    }

    #[inline]
    pub(in crate::slot) fn mark_explicit_key(&mut self) {
        self.depth_and_flags |= GROUP_HAS_EXPLICIT_KEY_BIT;
    }

    #[inline]
    pub(in crate::slot) fn clear_explicit_key(&mut self) {
        self.depth_and_flags &= !GROUP_HAS_EXPLICIT_KEY_BIT;
    }

    #[inline]
    pub(in crate::slot) fn is_movable(&self) -> bool {
        self.static_key == MOVABLE_STATIC_KEY && self.has_explicit_key()
    }

    #[inline]
    pub(in crate::slot) fn has_nodes(&self) -> bool {
        self.node_len_inline > 0
    }

    #[inline]
    pub(in crate::slot) fn matches_key(&self, key: GroupKey, side: &GroupSideData) -> bool {
        if self.static_key != key.static_key || self.ordinal != key.ordinal {
            return false;
        }
        match key.explicit_key() {
            None => !self.has_explicit_key(),
            Some(explicit) => self.has_explicit_key() && side.explicit_key(self) == Some(explicit),
        }
    }
}

#[derive(Clone, Default)]
struct GroupSideMaps {
    explicit_keys: HashMap<AnchorId, Key>,
    large_node_lens: HashMap<AnchorId, u32>,
    node_sources: HashMap<(u32, u32), Key>,
    large_child_groups: HashMap<(u32, u32), u32>,
}

impl GroupSideMaps {
    fn is_empty(&self) -> bool {
        self.explicit_keys.is_empty()
            && self.large_node_lens.is_empty()
            && self.node_sources.is_empty()
            && self.large_child_groups.is_empty()
    }
}

// Sparse side storage for groups with explicit keys, >= 65,535 direct nodes,
// or nodes emitted under a non-root branch path.
// Boxed lazily so `SlotTable` and `DetachedSubtree` pay only one word when unused.
#[derive(Clone, Default)]
pub(in crate::slot) struct GroupSideData(Option<Box<GroupSideMaps>>);

impl GroupSideData {
    #[inline]
    fn maps_mut(&mut self) -> &mut GroupSideMaps {
        self.0.get_or_insert_with(Default::default)
    }

    #[inline]
    pub(in crate::slot) fn explicit_key(&self, group: &GroupRecord) -> Option<Key> {
        if group.has_explicit_key() {
            self.0
                .as_deref()
                .and_then(|maps| maps.explicit_keys.get(&group.anchor).copied())
        } else {
            None
        }
    }

    #[inline]
    pub(in crate::slot) fn group_key(&self, group: &GroupRecord) -> GroupKey {
        GroupKey::new(group.static_key, self.explicit_key(group), group.ordinal)
    }

    #[inline]
    pub(in crate::slot) fn movable_id(&self, group: &GroupRecord) -> Option<Key> {
        group
            .is_movable()
            .then(|| self.explicit_key(group))
            .flatten()
    }

    #[inline]
    pub(in crate::slot) fn set_group_key(&mut self, group: &mut GroupRecord, key: GroupKey) {
        group.static_key = key.static_key;
        group.ordinal = key.ordinal;
        match key.explicit_key() {
            Some(explicit) => {
                group.mark_explicit_key();
                self.maps_mut().explicit_keys.insert(group.anchor, explicit);
            }
            None => {
                if group.has_explicit_key() {
                    if let Some(maps) = self.0.as_deref_mut() {
                        maps.explicit_keys.remove(&group.anchor);
                    }
                    group.clear_explicit_key();
                }
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn node_len(&self, group: &GroupRecord) -> u32 {
        if group.node_len_inline < LARGE_NODE_LEN_SENTINEL {
            u32::from(group.node_len_inline)
        } else {
            self.0
                .as_deref()
                .and_then(|maps| maps.large_node_lens.get(&group.anchor).copied())
                .unwrap_or(LARGE_NODE_LEN_SENTINEL as u32)
        }
    }

    #[inline]
    pub(in crate::slot) fn set_node_len(&mut self, group: &mut GroupRecord, len: u32) {
        if let Ok(inline) = u16::try_from(len)
            && inline < LARGE_NODE_LEN_SENTINEL
        {
            if group.node_len_inline == LARGE_NODE_LEN_SENTINEL
                && let Some(maps) = self.0.as_deref_mut()
            {
                maps.large_node_lens.remove(&group.anchor);
            }
            group.node_len_inline = inline;
        } else {
            group.node_len_inline = LARGE_NODE_LEN_SENTINEL;
            self.maps_mut().large_node_lens.insert(group.anchor, len);
        }
    }

    #[inline]
    pub(in crate::slot) fn node_source(
        &self,
        node: &NodeRecord,
        interner: &super::types::NodeSourceInterner,
    ) -> Key {
        let id = node.source_id();
        if id != super::types::NODE_SOURCE_SPILL_ID {
            return interner.resolve(id);
        }
        self.0
            .as_deref()
            .and_then(|maps| maps.node_sources.get(&node.side_key()).copied())
            .unwrap_or(BRANCH_PATH_ROOT)
    }

    #[inline]
    pub(in crate::slot) fn set_node_side(
        &mut self,
        interner: &mut super::types::NodeSourceInterner,
        node: &mut NodeRecord,
        source: Key,
        child_groups_before: u32,
    ) {
        let id = interner.intern(source);
        node.set_source_id(id);
        if id == super::types::NODE_SOURCE_SPILL_ID {
            self.maps_mut().node_sources.insert(node.side_key(), source);
        }
        if node.has_spilled_child_groups() {
            self.maps_mut()
                .large_child_groups
                .insert(node.side_key(), child_groups_before);
        }
    }

    pub(in crate::slot) fn spill_node_sources(
        &mut self,
        nodes: &mut [NodeRecord],
        interner: &super::types::NodeSourceInterner,
    ) {
        for node in nodes {
            let id = node.source_id();
            if id != super::types::NODE_SOURCE_ROOT_ID && id != super::types::NODE_SOURCE_SPILL_ID {
                let source = interner.resolve(id);
                node.set_source_id(super::types::NODE_SOURCE_SPILL_ID);
                self.maps_mut().node_sources.insert(node.side_key(), source);
            }
        }
    }

    pub(in crate::slot) fn reintern_node_sources(
        &mut self,
        nodes: &mut [NodeRecord],
        interner: &mut super::types::NodeSourceInterner,
    ) {
        let Some(maps) = self.0.as_deref_mut() else {
            return;
        };
        if maps.node_sources.is_empty() {
            return;
        }
        for node in nodes {
            if node.has_spilled_source()
                && let Some(&source) = maps.node_sources.get(&node.side_key())
            {
                let id = interner.intern(source);
                if id != super::types::NODE_SOURCE_SPILL_ID {
                    node.set_source_id(id);
                    maps.node_sources.remove(&node.side_key());
                }
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn node_child_groups_before(&self, node: &NodeRecord) -> u32 {
        let inline = node.inline_child_groups_before();
        if inline < super::types::NODE_RECORD_CHILD_GROUPS_SPILL {
            return u32::from(inline);
        }
        self.0
            .as_deref()
            .and_then(|maps| maps.large_child_groups.get(&node.side_key()).copied())
            .unwrap_or_else(|| u32::from(super::types::NODE_RECORD_CHILD_GROUPS_SPILL))
    }

    #[inline]
    pub(in crate::slot) fn remove_node_side(&mut self, node: &NodeRecord) {
        if !node.has_spilled_source() && !node.has_spilled_child_groups() {
            return;
        }
        if let Some(maps) = self.0.as_deref_mut() {
            if node.has_spilled_source() {
                maps.node_sources.remove(&node.side_key());
            }
            if node.has_spilled_child_groups() {
                maps.large_child_groups.remove(&node.side_key());
            }
        }
    }

    pub(in crate::slot) fn node_side_heap_bytes(&self) -> usize {
        self.0.as_deref().map_or(0, |maps| {
            maps.node_sources.capacity() * (size_of::<(u32, u32)>() + size_of::<Key>())
                + maps.large_child_groups.capacity() * (size_of::<(u32, u32)>() + size_of::<u32>())
        })
    }

    pub(in crate::slot) fn take_for_groups(
        &mut self,
        groups: &[GroupRecord],
        nodes: &[NodeRecord],
    ) -> Self {
        let Some(maps) = self.0.as_deref_mut() else {
            return Self::default();
        };
        if maps.is_empty() {
            return Self::default();
        }
        let mut taken = Self::default();
        if !maps.explicit_keys.is_empty() || !maps.large_node_lens.is_empty() {
            for group in groups {
                if group.has_explicit_key()
                    && let Some(explicit) = maps.explicit_keys.remove(&group.anchor)
                {
                    taken
                        .maps_mut()
                        .explicit_keys
                        .insert(group.anchor, explicit);
                }
                if group.node_len_inline == LARGE_NODE_LEN_SENTINEL
                    && let Some(len) = maps.large_node_lens.remove(&group.anchor)
                {
                    taken.maps_mut().large_node_lens.insert(group.anchor, len);
                }
            }
        }
        if !maps.node_sources.is_empty() || !maps.large_child_groups.is_empty() {
            for node in nodes {
                if node.has_spilled_source()
                    && let Some(source) = maps.node_sources.remove(&node.side_key())
                {
                    taken
                        .maps_mut()
                        .node_sources
                        .insert(node.side_key(), source);
                }
                if node.has_spilled_child_groups()
                    && let Some(count) = maps.large_child_groups.remove(&node.side_key())
                {
                    taken
                        .maps_mut()
                        .large_child_groups
                        .insert(node.side_key(), count);
                }
            }
        }
        taken
    }

    pub(in crate::slot) fn merge_from(&mut self, other: Self) {
        let Some(other) = other.0 else {
            return;
        };
        if other.is_empty() {
            return;
        }
        if self.0.is_none() {
            self.0 = Some(other);
            return;
        }
        let maps = self.maps_mut();
        if !other.explicit_keys.is_empty() {
            maps.explicit_keys.extend(other.explicit_keys);
        }
        if !other.large_node_lens.is_empty() {
            maps.large_node_lens.extend(other.large_node_lens);
        }
        if !other.node_sources.is_empty() {
            maps.node_sources.extend(other.node_sources);
        }
        if !other.large_child_groups.is_empty() {
            maps.large_child_groups.extend(other.large_child_groups);
        }
    }

    pub(in crate::slot) fn remap_for_groups(
        &mut self,
        groups: &[GroupRecord],
        map: &HashMap<AnchorId, AnchorId>,
    ) {
        let Some(old) = self.0.take() else {
            return;
        };
        if old.is_empty() {
            return;
        }
        let mut next_maps = GroupSideMaps::default();
        next_maps.explicit_keys.reserve(old.explicit_keys.len());
        next_maps.large_node_lens.reserve(old.large_node_lens.len());
        next_maps.node_sources = old.node_sources;
        next_maps.large_child_groups = old.large_child_groups;
        for group in groups {
            let next = map.get(&group.anchor).copied().unwrap_or(AnchorId::INVALID);
            if group.has_explicit_key()
                && let Some(&key) = old.explicit_keys.get(&group.anchor)
            {
                next_maps.explicit_keys.insert(next, key);
            }
            if group.node_len_inline == LARGE_NODE_LEN_SENTINEL
                && let Some(&len) = old.large_node_lens.get(&group.anchor)
            {
                next_maps.large_node_lens.insert(next, len);
            }
        }
        if !next_maps.is_empty() {
            self.0 = Some(Box::new(next_maps));
        }
    }

    pub(in crate::slot) fn clear(&mut self) {
        if let Some(maps) = self.0.as_deref_mut() {
            maps.explicit_keys.clear();
            maps.large_node_lens.clear();
            maps.node_sources.clear();
            maps.large_child_groups.clear();
        }
    }

    pub(in crate::slot) fn shrink_to_fit(&mut self) {
        let Some(maps) = self.0.as_deref_mut() else {
            return;
        };
        if maps.is_empty() {
            self.0 = None;
            return;
        }
        maps.explicit_keys.shrink_to_fit();
        maps.large_node_lens.shrink_to_fit();
        maps.node_sources.shrink_to_fit();
        maps.large_child_groups.shrink_to_fit();
    }
}

#[derive(Clone, Copy)]
pub(in crate::slot) struct GroupSiblingRecord {
    pub(in crate::slot) key: GroupKey,
    pub(in crate::slot) parent_anchor: AnchorId,
    pub(in crate::slot) anchor: AnchorId,
}

impl SlotTable {
    pub(in crate::slot) fn group_count(&self) -> usize {
        self.groups.len()
    }

    #[inline]
    pub(in crate::slot) fn active_group_index(&self, anchor: AnchorId) -> Option<usize> {
        let stored = self.anchors.active_index(anchor)?;
        if stored < self.groups.len() && !self.group_index_may_be_stale(stored) {
            return Some(stored);
        }
        self.locate_stale_group_index(stored, anchor)
    }

    /// The index of an open writer frame's group: the index the frame opened
    /// with while that group still sits there, else the anchor's lookup.
    #[inline]
    pub(in crate::slot) fn open_group_index(
        &self,
        anchor: AnchorId,
        index: usize,
    ) -> Option<usize> {
        if self
            .groups
            .get(index)
            .is_some_and(|group| group.anchor == anchor)
        {
            return Some(index);
        }
        self.moved_open_group_index(anchor)
    }

    #[cold]
    #[inline(never)]
    fn moved_open_group_index(&self, anchor: AnchorId) -> Option<usize> {
        self.active_group_index(anchor)
    }

    #[cold]
    #[inline(never)]
    fn locate_stale_group_index(&self, stored: usize, anchor: AnchorId) -> Option<usize> {
        if stored >= self.groups.len() {
            log::error!(
                "group anchor {anchor:?} points to active group index {stored}, but the slot table has only {} active groups",
                self.groups.len()
            );
            return None;
        }
        let group_index = self.resolve_group_index(stored, anchor);
        if group_index.is_none() {
            log::error!(
                "group anchor {anchor:?} holds stale index {stored}, but no group within {} places after it has that anchor",
                self.stale_group_inserts()
            );
        }
        group_index
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn group_anchor_state(&self, anchor: AnchorId) -> Option<AnchorState> {
        self.anchors.state(anchor)
    }

    #[cfg(test)]
    pub(in crate::slot) fn current_group_index(&self, anchor: AnchorId) -> usize {
        self.active_group_index(anchor)
            .expect("group anchor should resolve to an active group")
    }

    pub(in crate::slot) fn recover_group_index_from_recorded_anchor(
        &mut self,
        anchor: AnchorId,
    ) -> Option<usize> {
        if !anchor.is_valid() {
            return None;
        }
        let group_index = self
            .groups
            .iter()
            .position(|group| group.anchor == anchor)?;
        if self.anchors.state(anchor).is_none() {
            log::error!(
                "group anchor {anchor:?} exists in the active group table at index {group_index}, but the anchor registry has no matching generation"
            );
            return None;
        }
        log::error!(
            "repairing group anchor {anchor:?} active index from group table record at index {group_index}"
        );
        self.anchors.set_active(anchor, group_index);
        Some(group_index)
    }

    #[cfg(test)]
    #[inline(always)]
    pub(in crate::slot) fn group_anchor_at_index(&self, group_index: usize) -> AnchorId {
        self.groups[group_index].anchor
    }

    #[inline(always)]
    pub(in crate::slot) fn group_scope_at_index(
        &self,
        group_index: usize,
    ) -> Option<RecomposeScope> {
        let Some(group) = self.groups.get(group_index) else {
            log::error!("slot table ignored scope lookup for missing group index {group_index}");
            return None;
        };
        group.scope.clone()
    }

    #[inline(always)]
    pub(in crate::slot) fn group_subtree_len_at_index(&self, group_index: usize) -> usize {
        let Some(group) = self.groups.get(group_index) else {
            log::error!(
                "slot table returned zero subtree length for missing group index {group_index}"
            );
            return 0;
        };
        group.subtree_len as usize
    }

    #[cfg(test)]
    #[inline(always)]
    pub(in crate::slot) fn group_subtree_end_at_index(&self, group_index: usize) -> usize {
        group_index + self.group_subtree_len_at_index(group_index)
    }

    #[inline(always)]
    pub(in crate::slot) fn group_subtree_range_at_index(
        &self,
        root_index: usize,
    ) -> Option<SubtreeRange> {
        let len = self.groups.get(root_index)?.subtree_len as usize;
        let end = root_index.checked_add(len)?;
        (len > 0 && end <= self.groups.len()).then(|| SubtreeRange::from_root_len(root_index, len))
    }

    #[cfg(test)]
    pub(in crate::slot) fn group_explicit_key_at(&self, group_index: usize) -> Option<Key> {
        self.group_side.explicit_key(&self.groups[group_index])
    }

    #[cfg(test)]
    pub(in crate::slot) fn group_subtree_node_count_at_index(&self, group_index: usize) -> usize {
        self.groups[group_index].subtree_node_count as usize
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn group_depth_at_index(&self, group_index: usize) -> usize {
        self.groups[group_index].depth() as usize
    }

    #[inline(always)]
    pub(in crate::slot) fn group_sibling_record_at_index_checked(
        &self,
        group_index: usize,
    ) -> Option<GroupSiblingRecord> {
        self.groups
            .get(group_index)
            .map(|group| GroupSiblingRecord {
                key: self.group_side.group_key(group),
                parent_anchor: group.parent_anchor,
                anchor: group.anchor,
            })
    }

    pub(in crate::slot) fn active_group_index_for_handle(
        &self,
        group: ActiveGroupId,
    ) -> Option<usize> {
        let group_index = group.index();
        let Some(record) = self.groups.get(group_index) else {
            log::error!("active group handle {group:?} points past active group storage");
            return None;
        };
        if record.generation != group.generation() {
            log::error!(
                "active group handle {group:?} generation does not match active group generation {:?}",
                record.generation
            );
            return None;
        }
        Some(group_index)
    }

    pub(in crate::slot) fn active_group_id_at_index(
        &self,
        group_index: usize,
    ) -> Option<ActiveGroupId> {
        let Some(record) = self.groups.get(group_index) else {
            log::error!("active group index {group_index} is outside active group storage");
            return None;
        };
        Some(ActiveGroupId::new(group_index, record.generation))
    }

    pub(in crate::slot) fn try_active_group_anchor(
        &self,
        group: ActiveGroupId,
    ) -> Option<AnchorId> {
        let group_index = self.active_group_index_for_handle(group)?;
        self.groups.get(group_index).map(|group| group.anchor)
    }

    #[cfg(test)]
    pub(in crate::slot) fn active_group_anchor(&self, group: ActiveGroupId) -> AnchorId {
        self.try_active_group_anchor(group)
            .expect("active group handle should resolve to an anchor")
    }

    #[inline(always)]
    pub(in crate::slot) fn direct_child_range(&self, parent_anchor: AnchorId) -> DirectChildRange {
        if !parent_anchor.is_valid() {
            DirectChildRange::new(0, self.group_count())
        } else {
            let Some(parent_index) = self.active_group_index(parent_anchor) else {
                let end = self.group_count();
                return DirectChildRange::new(end, end);
            };
            self.direct_child_range_at(parent_anchor, parent_index)
        }
    }

    /// The child range of `parent_anchor`'s group, which sits at
    /// `parent_index`.
    #[inline(always)]
    pub(in crate::slot) fn direct_child_range_at(
        &self,
        parent_anchor: AnchorId,
        parent_index: usize,
    ) -> DirectChildRange {
        if !parent_anchor.is_valid() {
            return DirectChildRange::new(0, self.group_count());
        }
        let start = parent_index + 1;
        let declared_end = parent_index.checked_add(self.group_subtree_len_at_index(parent_index));
        let end = match declared_end {
            Some(end) if start <= end && end <= self.group_count() => end,
            _ => {
                log::error!(
                    "slot table clamped the child range of parent {parent_anchor:?}: declared end {declared_end:?} lies outside {} active groups",
                    self.group_count()
                );
                self.group_count()
            }
        };
        DirectChildRange::new(start, end)
    }

    pub(in crate::slot) fn direct_child_anchor_at_cursor(
        &self,
        cursor: ChildCursor,
    ) -> Option<AnchorId> {
        self.direct_child_sibling_record_at_cursor(cursor)
            .map(|group| group.anchor)
    }

    pub(in crate::slot) fn direct_child_sibling_record_at_cursor(
        &self,
        cursor: ChildCursor,
    ) -> Option<GroupSiblingRecord> {
        self.direct_child_sibling_record_at(cursor.parent(), cursor.index())
    }

    fn direct_child_sibling_record_at(
        &self,
        parent_anchor: AnchorId,
        child_index: usize,
    ) -> Option<GroupSiblingRecord> {
        self.direct_child_sibling_record_in(
            self.direct_child_range(parent_anchor),
            ChildCursor::new(parent_anchor, child_index),
        )
    }

    /// The direct child at `cursor` among `siblings`, the cursor parent's
    /// child range.
    pub(in crate::slot) fn direct_child_sibling_record_in(
        &self,
        siblings: DirectChildRange,
        cursor: ChildCursor,
    ) -> Option<GroupSiblingRecord> {
        if !siblings.contains_index(cursor.index()) {
            return None;
        }
        let group = self.group_sibling_record_at_index_checked(cursor.index())?;
        (group.parent_anchor == cursor.parent()).then_some(group)
    }

    pub(in crate::slot) fn child_cursor_boundary_is_valid(&self, cursor: ChildCursor) -> bool {
        if cursor.parent().is_valid() && self.active_group_index(cursor.parent()).is_none() {
            return false;
        }
        let siblings = self.direct_child_range(cursor.parent());
        if !(siblings.start() <= cursor.index() && cursor.index() <= siblings.end()) {
            return false;
        }
        if cursor.index() == siblings.end() {
            return true;
        }
        self.group_sibling_record_at_index_checked(cursor.index())
            .is_some_and(|group| group.parent_anchor == cursor.parent())
    }
}
