use std::ops::{Deref, DerefMut};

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

impl AsRef<Self> for GroupRecord {
    #[inline]
    fn as_ref(&self) -> &Self {
        self
    }
}

impl AsMut<Self> for GroupRecord {
    #[inline]
    fn as_mut(&mut self) -> &mut Self {
        self
    }
}

// Detached group carrying its optional explicit key inline (`explicit_key` is
// valid iff `record.has_explicit_key()`), so detaching subtrees with explicit
// or movable keys never allocates side maps.
#[derive(Clone)]
pub(in crate::slot) struct DetachedGroup {
    pub(super) record: GroupRecord,
    explicit_key: Key,
}

impl DetachedGroup {
    #[inline]
    pub(super) fn new(record: GroupRecord, explicit_key: Option<Key>) -> Self {
        Self {
            record,
            explicit_key: explicit_key.unwrap_or(Key(0)),
        }
    }

    #[inline]
    pub(super) fn explicit_key(&self) -> Option<Key> {
        self.record.has_explicit_key().then_some(self.explicit_key)
    }

    #[inline]
    pub(super) fn group_key(&self) -> GroupKey {
        GroupKey::new(
            self.record.static_key,
            self.explicit_key(),
            self.record.ordinal,
        )
    }

    #[inline]
    pub(super) fn movable_id(&self) -> Option<Key> {
        self.record.is_movable().then_some(self.explicit_key)
    }

    #[inline]
    pub(super) fn set_group_key(&mut self, key: GroupKey) {
        self.record.static_key = key.static_key;
        self.record.ordinal = key.ordinal;
        match key.explicit_key() {
            Some(explicit) => {
                self.record.mark_explicit_key();
                self.explicit_key = explicit;
            }
            None => {
                self.record.clear_explicit_key();
                self.explicit_key = Key(0);
            }
        }
    }
}

impl Deref for DetachedGroup {
    type Target = GroupRecord;

    #[inline]
    fn deref(&self) -> &GroupRecord {
        &self.record
    }
}

impl DerefMut for DetachedGroup {
    #[inline]
    fn deref_mut(&mut self) -> &mut GroupRecord {
        &mut self.record
    }
}

impl AsRef<GroupRecord> for DetachedGroup {
    #[inline]
    fn as_ref(&self) -> &GroupRecord {
        &self.record
    }
}

impl AsMut<GroupRecord> for DetachedGroup {
    #[inline]
    fn as_mut(&mut self) -> &mut GroupRecord {
        &mut self.record
    }
}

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
    pub(in crate::slot) fn take_for_stream(&mut self) -> Self {
        Self {
            static_key: self.static_key,
            parent_anchor: self.parent_anchor,
            anchor: self.anchor,
            scope: self.scope.take(),
            ordinal: self.ordinal,
            subtree_len: self.subtree_len,
            payload_start: self.payload_start,
            payload_len: self.payload_len,
            node_start: self.node_start,
            subtree_node_count: self.subtree_node_count,
            generation: self.generation,
            depth_and_flags: self.depth_and_flags,
            node_len_inline: self.node_len_inline,
        }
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
    pub(in crate::slot) fn matches_key(
        &self,
        key: &GroupKey,
        explicit_keys: &ExplicitKeyMap,
    ) -> bool {
        if self.static_key != key.static_key || self.ordinal != key.ordinal {
            return false;
        }
        match key.explicit_key() {
            None => !self.has_explicit_key(),
            Some(explicit) => {
                self.has_explicit_key() && explicit_keys.explicit_key(self) == Some(explicit)
            }
        }
    }
}

#[inline]
fn pack_pair((a, b): (u32, u32)) -> u64 {
    u64::from(a) | (u64::from(b) << 32)
}

use super::small_u64_map::SmallU64Map;

// Explicit keys for active groups in a `SlotTable` (detached groups carry
// their explicit key inline in `DetachedGroup`).
#[derive(Clone, Default)]
pub(in crate::slot) struct ExplicitKeyMap(SmallU64Map);

impl ExplicitKeyMap {
    #[inline]
    pub(in crate::slot) fn insert(&mut self, anchor: AnchorId, explicit: Key) {
        self.0.insert(anchor.to_u64(), explicit.0);
    }

    #[inline]
    pub(in crate::slot) fn remove(&mut self, anchor: AnchorId) -> Option<Key> {
        self.0.remove(anchor.to_u64()).map(Key)
    }

    #[inline]
    pub(in crate::slot) fn explicit_key(&self, group: &GroupRecord) -> Option<Key> {
        if !group.has_explicit_key() {
            return None;
        }
        self.0.get(group.anchor.to_u64()).map(Key)
    }

    #[inline]
    pub(in crate::slot) fn group_key(&self, group: &GroupRecord) -> GroupKey {
        GroupKey::new(group.static_key, self.explicit_key(group), group.ordinal)
    }

    #[inline]
    pub(in crate::slot) fn set_group_key(&mut self, group: &mut GroupRecord, key: GroupKey) {
        group.static_key = key.static_key;
        group.ordinal = key.ordinal;
        match key.explicit_key() {
            Some(explicit) => {
                group.mark_explicit_key();
                self.insert(group.anchor, explicit);
            }
            None => {
                if group.has_explicit_key() {
                    self.remove(group.anchor);
                    group.clear_explicit_key();
                }
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn clear(&mut self) {
        self.0.clear();
    }

    #[inline]
    pub(in crate::slot) fn shrink_to_fit(&mut self) {
        self.0.shrink_to_fit();
    }
}

#[derive(Clone, Default)]
struct GroupSideMaps {
    large_node_lens: HashMap<u64, u64>,
    node_sources: HashMap<u64, u64>,
    large_child_groups: HashMap<u64, u64>,
}

impl GroupSideMaps {
    fn is_empty(&self) -> bool {
        self.large_node_lens.is_empty()
            && self.node_sources.is_empty()
            && self.large_child_groups.is_empty()
    }
}

// Sparse side storage for rare overflow metadata (>= 65,535 direct nodes or
// spilled node branch paths / child-group counts). Boxed lazily so
// `DetachedSubtree` pays only 8 B when empty.
#[derive(Clone, Default)]
pub(in crate::slot) struct GroupSideData(Option<Box<GroupSideMaps>>);

const _: () = assert!(
    size_of::<GroupSideData>() == size_of::<usize>(),
    "GroupSideData stays one word so DetachedSubtree stays compact"
);

impl GroupSideData {
    #[cold]
    #[inline(never)]
    fn maps_mut(&mut self) -> &mut GroupSideMaps {
        self.0.get_or_insert_with(Default::default)
    }

    #[cold]
    #[inline(never)]
    fn node_len_slow(&self, anchor: AnchorId) -> u32 {
        self.0
            .as_deref()
            .and_then(|maps| maps.large_node_lens.get(&anchor.to_u64()).copied())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| u32::from(LARGE_NODE_LEN_SENTINEL))
    }

    #[inline]
    pub(in crate::slot) fn node_len(&self, group: &GroupRecord) -> u32 {
        if group.node_len_inline < LARGE_NODE_LEN_SENTINEL {
            u32::from(group.node_len_inline)
        } else {
            self.node_len_slow(group.anchor)
        }
    }

    #[cold]
    #[inline(never)]
    fn set_node_len_slow(&mut self, anchor: AnchorId, len: Option<u32>) {
        match len {
            Some(len) => {
                self.maps_mut()
                    .large_node_lens
                    .insert(anchor.to_u64(), u64::from(len));
            }
            None => {
                if let Some(maps) = self.0.as_deref_mut() {
                    maps.large_node_lens.remove(&anchor.to_u64());
                }
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn set_node_len(&mut self, group: &mut GroupRecord, len: u32) {
        if let Ok(inline) = u16::try_from(len)
            && inline < LARGE_NODE_LEN_SENTINEL
        {
            if group.node_len_inline == LARGE_NODE_LEN_SENTINEL {
                self.set_node_len_slow(group.anchor, None);
            }
            group.node_len_inline = inline;
        } else {
            group.node_len_inline = LARGE_NODE_LEN_SENTINEL;
            self.set_node_len_slow(group.anchor, Some(len));
        }
    }

    #[cold]
    #[inline(never)]
    fn node_source_slow(&self, key: (u32, u32)) -> Key {
        self.0
            .as_deref()
            .and_then(|maps| maps.node_sources.get(&pack_pair(key)).copied())
            .map_or(BRANCH_PATH_ROOT, Key)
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
        self.node_source_slow(node.side_key())
    }

    #[cold]
    #[inline(never)]
    fn set_node_side_slow(
        &mut self,
        key: (u32, u32),
        spilled_source: Option<Key>,
        spilled_child_groups: Option<u32>,
    ) {
        let packed = pack_pair(key);
        let maps = self.maps_mut();
        if let Some(source) = spilled_source {
            maps.node_sources.insert(packed, source.0);
        }
        if let Some(count) = spilled_child_groups {
            maps.large_child_groups.insert(packed, u64::from(count));
        }
    }

    #[inline]
    pub(in crate::slot) fn set_node_side(
        &mut self,
        node: &mut NodeRecord,
        (source, id): (Key, u16),
        child_groups_before: u32,
    ) {
        node.set_source_id(id);
        let spilled_source = (id == super::types::NODE_SOURCE_SPILL_ID).then_some(source);
        let spilled_child_groups = node
            .has_spilled_child_groups()
            .then_some(child_groups_before);
        if spilled_source.is_some() || spilled_child_groups.is_some() {
            self.set_node_side_slow(node.side_key(), spilled_source, spilled_child_groups);
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn insert_spilled_node_source(&mut self, node: &NodeRecord, source: Key) {
        self.maps_mut()
            .node_sources
            .insert(pack_pair(node.side_key()), source.0);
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
            if node.has_spilled_source() {
                let packed = pack_pair(node.side_key());
                if let Some(&source) = maps.node_sources.get(&packed) {
                    let id = interner.intern(Key(source));
                    if id != super::types::NODE_SOURCE_SPILL_ID {
                        node.set_source_id(id);
                        maps.node_sources.remove(&packed);
                    }
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn node_child_groups_before_slow(&self, key: (u32, u32)) -> u32 {
        self.0
            .as_deref()
            .and_then(|maps| maps.large_child_groups.get(&pack_pair(key)).copied())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| u32::from(super::types::NODE_RECORD_CHILD_GROUPS_SPILL))
    }

    #[inline]
    pub(in crate::slot) fn node_child_groups_before(&self, node: &NodeRecord) -> u32 {
        let inline = node.inline_child_groups_before();
        if inline < super::types::NODE_RECORD_CHILD_GROUPS_SPILL {
            return u32::from(inline);
        }
        self.node_child_groups_before_slow(node.side_key())
    }

    #[cold]
    #[inline(never)]
    fn remove_node_side_slow(&mut self, key: (u32, u32), source: bool, child_groups: bool) {
        if let Some(maps) = self.0.as_deref_mut() {
            let packed = pack_pair(key);
            if source {
                maps.node_sources.remove(&packed);
            }
            if child_groups {
                maps.large_child_groups.remove(&packed);
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn remove_node_side(&mut self, node: &NodeRecord) {
        let source = node.has_spilled_source();
        let child_groups = node.has_spilled_child_groups();
        if source || child_groups {
            self.remove_node_side_slow(node.side_key(), source, child_groups);
        }
    }

    pub(in crate::slot) fn node_side_heap_bytes(&self) -> usize {
        self.0.as_deref().map_or(0, |maps| {
            (maps.node_sources.capacity() + maps.large_child_groups.capacity())
                * (size_of::<u64>() + size_of::<u64>())
        })
    }

    #[inline(never)]
    pub(in crate::slot) fn take_rare_for_groups<G: AsRef<GroupRecord>>(
        &mut self,
        groups: &[G],
        nodes: &[NodeRecord],
    ) -> Self {
        let Some(maps) = self.0.as_deref_mut() else {
            return Self::default();
        };
        if maps.is_empty() {
            return Self::default();
        }
        let mut taken = Self::default();
        if !maps.large_node_lens.is_empty() {
            for group in groups {
                let group = group.as_ref();
                if group.node_len_inline == LARGE_NODE_LEN_SENTINEL
                    && let Some(len) = maps.large_node_lens.remove(&group.anchor.to_u64())
                {
                    taken
                        .maps_mut()
                        .large_node_lens
                        .insert(group.anchor.to_u64(), len);
                }
            }
        }
        if !maps.node_sources.is_empty() || !maps.large_child_groups.is_empty() {
            for node in nodes {
                let packed = pack_pair(node.side_key());
                if node.has_spilled_source()
                    && let Some(source) = maps.node_sources.remove(&packed)
                {
                    taken.maps_mut().node_sources.insert(packed, source);
                }
                if node.has_spilled_child_groups()
                    && let Some(count) = maps.large_child_groups.remove(&packed)
                {
                    taken.maps_mut().large_child_groups.insert(packed, count);
                }
            }
        }
        taken
    }

    #[inline(never)]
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

    #[inline(never)]
    pub(in crate::slot) fn remap_for_groups<G: AsRef<GroupRecord>>(
        &mut self,
        groups: &[G],
        map: &HashMap<AnchorId, AnchorId>,
    ) {
        let Some(old) = self.0.take() else {
            return;
        };
        if old.is_empty() {
            return;
        }
        let mut next_maps = GroupSideMaps::default();
        next_maps.large_node_lens.reserve(old.large_node_lens.len());
        next_maps.node_sources = old.node_sources;
        next_maps.large_child_groups = old.large_child_groups;
        for group in groups {
            let group = group.as_ref();
            let next = map.get(&group.anchor).copied().unwrap_or(AnchorId::INVALID);
            if group.node_len_inline == LARGE_NODE_LEN_SENTINEL
                && let Some(&len) = old.large_node_lens.get(&group.anchor.to_u64())
            {
                next_maps.large_node_lens.insert(next.to_u64(), len);
            }
        }
        if !next_maps.is_empty() {
            self.0 = Some(Box::new(next_maps));
        }
    }

    pub(in crate::slot) fn clear(&mut self) {
        if let Some(maps) = self.0.as_deref_mut() {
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
        self.active_group_index_from_stored(stored, anchor)
    }

    #[inline]
    pub(in crate::slot) fn active_group_index_from_stored(
        &self,
        stored: usize,
        anchor: AnchorId,
    ) -> Option<usize> {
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
        if stored < self.groups.len()
            && let Some(group_index) = self.resolve_group_index(stored, anchor)
        {
            return Some(group_index);
        }
        if self.insert_run_is_parked() && self.parked_anchor_logical_index(anchor).is_some() {
            return None;
        }
        if stored >= self.groups.len() {
            log::error!(
                "group anchor {anchor:?} points to active group index {stored}, but the slot table has only {} active groups",
                self.groups.len()
            );
        } else {
            log::error!(
                "group anchor {anchor:?} holds stale index {stored}, but no group within {} places after it has that anchor",
                self.stale_group_inserts()
            );
        }
        None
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
        self.explicit_keys.explicit_key(&self.groups[group_index])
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
                key: self.explicit_keys.group_key(group),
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
            Some(end)
                if start <= self.group_count()
                    && end <= self.group_count() + self.parked_group_count() =>
            {
                self.group_count()
            }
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
