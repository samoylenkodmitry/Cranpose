use std::{
    any::{Any, TypeId},
    marker::PhantomData,
};

use smallvec::SmallVec;

use super::{DeferredDrop, DetachedGroup, GroupSideData, MOVABLE_STATIC_KEY, checked_usize_to_u32};
use crate::{AnchorId, Key, NodeId, PackedNodeId, RecomposeScope, collections::map::HashSet};

/// The root nodes of a group's subtree: most groups have a few, kept inline.
pub(crate) type RootNodeIds = SmallVec<[NodeId; 4]>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotPassMode {
    Compose,
    Recompose,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NodeLifecycle {
    Active,
    RetainedDetached,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GroupKey {
    pub(crate) static_key: Key,
    explicit_key: Key,
    pub(crate) ordinal: u32,
    has_explicit_key: bool,
}

const _: () = assert!(size_of::<GroupKey>() <= 24, "GroupKey stays at most 24 B");

impl GroupKey {
    pub(crate) fn new(static_key: Key, explicit_key: Option<Key>, ordinal: u32) -> Self {
        Self {
            static_key,
            explicit_key: explicit_key.unwrap_or(Key(0)),
            ordinal,
            has_explicit_key: explicit_key.is_some(),
        }
    }

    #[inline]
    pub(crate) fn explicit_key(self) -> Option<Key> {
        self.has_explicit_key.then_some(self.explicit_key)
    }

    pub(crate) fn is_movable(self) -> bool {
        self.static_key == MOVABLE_STATIC_KEY && self.has_explicit_key
    }

    pub(crate) fn movable_id(self) -> Option<Key> {
        self.is_movable().then_some(self.explicit_key)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct GroupKeySeed {
    pub(crate) static_key: Key,
    pub(crate) explicit_key: Option<Key>,
    pub(crate) exact: bool,
}

impl GroupKeySeed {
    pub(crate) fn unkeyed(static_key: Key) -> Self {
        Self {
            static_key,
            explicit_key: None,
            exact: false,
        }
    }

    pub(crate) fn keyed(static_key: Key, explicit_key: Key) -> Self {
        Self {
            static_key,
            explicit_key: Some(explicit_key),
            exact: false,
        }
    }

    pub(crate) fn movable(id: Key) -> Self {
        Self {
            static_key: MOVABLE_STATIC_KEY,
            explicit_key: Some(id),
            exact: true,
        }
    }

    pub(crate) fn movable_placeholder(id: Key) -> Self {
        Self {
            static_key: super::MOVABLE_PLACEHOLDER_STATIC_KEY,
            explicit_key: Some(id),
            exact: true,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct ActiveGroupId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl ActiveGroupId {
    pub(crate) fn new(index: usize, generation: u32) -> Self {
        Self {
            index: checked_usize_to_u32(index, "active group id index"),
            generation,
        }
    }

    pub(crate) fn index(self) -> usize {
        self.index as usize
    }

    pub(crate) fn generation(self) -> u32 {
        self.generation
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct PayloadAnchor {
    id: u32,
    generation: u32,
}

impl PayloadAnchor {
    #[cfg(test)]
    pub(crate) fn with_generation(self, generation: u32) -> Self {
        Self {
            id: self.id,
            generation,
        }
    }

    pub(crate) const INVALID: Self = Self {
        id: 0,
        generation: 0,
    };

    // High 3 bits of the packed generation word inside `PayloadRecord` hold `PayloadKind`.
    pub(super) const MAX_GENERATION: u32 = (1 << PAYLOAD_KIND_SHIFT) - 1;

    pub(crate) fn new(id: usize, generation: u32) -> Self {
        Self {
            id: checked_usize_to_u32(id, "payload anchor id"),
            generation,
        }
    }

    pub(crate) fn id(self) -> usize {
        self.id as usize
    }

    pub(crate) fn generation(self) -> u32 {
        self.generation
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct ValueSlotId {
    pub(crate) anchor: PayloadAnchor,
    storage_id: usize,
}

impl ValueSlotId {
    pub(crate) fn new_for_table(anchor: PayloadAnchor, storage_id: usize) -> Self {
        Self { anchor, storage_id }
    }

    pub(crate) fn anchor(self) -> PayloadAnchor {
        self.anchor
    }

    pub(crate) fn storage_id(self) -> usize {
        self.storage_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GroupStartKind {
    Inserted,
    Reused,
    Moved,
    Restored,
}

pub(crate) struct GroupStart<G> {
    pub(crate) group: G,
    pub(crate) anchor: AnchorId,
    pub(crate) scope: Option<RecomposeScope>,
    pub(crate) kind: GroupStartKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NodeSlotUpdate {
    Reused {
        id: NodeId,
        generation: u32,
    },
    Inserted {
        id: NodeId,
        generation: u32,
    },
    Replaced {
        old_id: NodeId,
        old_generation: u32,
        new_id: NodeId,
        new_generation: u32,
    },
}

const PAYLOAD_KIND_SHIFT: u32 = 29;
const PAYLOAD_GENERATION_MASK: u32 = (1 << PAYLOAD_KIND_SHIFT) - 1;

pub(super) struct PayloadRecord {
    anchor_id: u32,
    // Low 29 bits store the anchor generation; high 3 bits store `PayloadKind`.
    anchor_gen_and_kind: u32,
    pub(super) payload_type: &'static PayloadType,
    pub(super) source: Key,
    pub(super) value: super::PayloadValue,
}

const _: () = assert!(
    size_of::<Option<PayloadRecord>>() <= 40,
    "Option<PayloadRecord> stays at most 40 B"
);

pub(crate) struct PayloadType {
    pub(super) type_id: TypeId,
    // For messages and dumps in a debug build. The names of the types that a
    // large app remembers take 100 KB, so a release leaves them out.
    #[cfg(debug_assertions)]
    type_name: fn() -> &'static str,
    pub(super) fresh: Option<fn() -> std::rc::Rc<dyn Any>>,
}

struct PlainPayloadType<T>(PhantomData<T>);

impl<T: 'static> PlainPayloadType<T> {
    const TYPE: PayloadType = PayloadType {
        type_id: TypeId::of::<T>(),
        #[cfg(debug_assertions)]
        type_name: std::any::type_name::<T>,
        fresh: None,
    };
}

struct EffectPayloadType<T>(PhantomData<T>);

impl<T: Default + 'static> EffectPayloadType<T> {
    const TYPE: PayloadType = PayloadType {
        type_id: TypeId::of::<crate::Owned<T>>(),
        #[cfg(debug_assertions)]
        type_name: std::any::type_name::<crate::Owned<T>>,
        fresh: Some(fresh_effect_value::<T>),
    };
}

fn fresh_effect_value<T: Default + 'static>() -> std::rc::Rc<dyn Any> {
    crate::Owned::new(T::default()).into_any_rc()
}

// Types compare by their id and show their name: the name is read only
// when a mismatch is shown.
impl PartialEq for PayloadType {
    fn eq(&self, other: &Self) -> bool {
        self.type_id == other.type_id
    }
}

impl Eq for PayloadType {}

impl std::fmt::Debug for PayloadType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.type_name())
    }
}

impl PayloadType {
    #[cfg(debug_assertions)]
    pub(super) fn type_name(&self) -> &'static str {
        (self.type_name)()
    }

    #[cfg(not(debug_assertions))]
    pub(super) fn type_name(&self) -> &'static str {
        "unnamed in a release build"
    }

    pub(super) fn of<T: 'static>() -> &'static Self {
        &PlainPayloadType::<T>::TYPE
    }

    pub(super) fn effect<T: Default + 'static>() -> &'static Self {
        &EffectPayloadType::<T>::TYPE
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PayloadKind {
    Remember,
    Param,
    Return,
    Effect,
    Internal,
}

impl PayloadKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Remember => "remember",
            Self::Param => "param",
            Self::Return => "return",
            Self::Effect => "effect",
            Self::Internal => "internal",
        }
    }

    const fn to_bits(self) -> u32 {
        match self {
            Self::Remember => 0,
            Self::Param => 1,
            Self::Return => 2,
            Self::Effect => 3,
            Self::Internal => 4,
        }
    }

    const fn from_bits(bits: u32) -> Self {
        match bits {
            0 => Self::Remember,
            1 => Self::Param,
            2 => Self::Return,
            3 => Self::Effect,
            _ => Self::Internal,
        }
    }
}

const NODE_RECORD_DETACHED_BIT: u16 = 1 << 15;
pub(in crate::slot) const NODE_RECORD_CHILD_GROUPS_SPILL: u16 = !NODE_RECORD_DETACHED_BIT;

#[derive(Clone, Copy)]
pub(super) struct NodeRecord {
    id: u32,
    pub(super) parent_id: PackedNodeId,
    pub(super) generation: u32,
    // Low 15 bits: direct child groups composed before this node (`0..=32766`
    // inline; `NODE_RECORD_CHILD_GROUPS_SPILL` spills exact count to
    // `GroupSideData::large_child_groups`). Bit 15: `NodeLifecycle::RetainedDetached`.
    child_groups_and_lifecycle: u16,
    // Thread-interned `Key` id (`0` = `BRANCH_PATH_ROOT`, `u16::MAX` spills to
    // `GroupSideData::node_sources`).
    source_id: u16,
}

const _: () = assert!(
    size_of::<NodeRecord>() <= 16,
    "NodeRecord stays at most 16 B"
);

pub(in crate::slot) use super::node_source_interner::NODE_SOURCE_SPILL_ID;
pub(super) use super::node_source_interner::{
    DetachedNodeSources, NODE_SOURCE_ROOT_ID, NodeSourceInterner,
};

// No node has the largest id: a parent's id packs it as the absence of one.
impl super::runs::RunEntry for NodeRecord {
    const VACANT: Self = Self {
        id: u32::MAX,
        parent_id: PackedNodeId::NONE,
        generation: 0,
        child_groups_and_lifecycle: 0,
        source_id: NODE_SOURCE_ROOT_ID,
    };

    #[inline]
    fn is_vacant(self) -> bool {
        self.id == Self::VACANT.id
    }

    #[inline]
    fn word(&mut self) -> &mut u32 {
        &mut self.id
    }
}

impl NodeRecord {
    pub(super) fn with_lifecycle(
        id: NodeId,
        parent_id: Option<NodeId>,
        generation: u32,
        lifecycle: NodeLifecycle,
        child_groups_before: u32,
    ) -> Self {
        let id = u32::try_from(id.0).expect("node id exceeds 32-bit packed range");
        let inline_groups = u16::try_from(child_groups_before)
            .ok()
            .filter(|&count| count < NODE_RECORD_CHILD_GROUPS_SPILL)
            .unwrap_or(NODE_RECORD_CHILD_GROUPS_SPILL);
        let lifecycle_bit = match lifecycle {
            NodeLifecycle::Active => 0,
            NodeLifecycle::RetainedDetached => NODE_RECORD_DETACHED_BIT,
        };
        Self {
            id,
            parent_id: PackedNodeId::from(parent_id),
            generation,
            child_groups_and_lifecycle: inline_groups | lifecycle_bit,
            source_id: NODE_SOURCE_ROOT_ID,
        }
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the branch bounds id.0 below u32::MAX"
    )]
    pub(in crate::slot) fn active_inline(
        id: NodeId,
        parent_id: Option<NodeId>,
        generation: u32,
        child_groups_before: u16,
        source_id: u16,
    ) -> Self {
        debug_assert!(
            child_groups_before < NODE_RECORD_CHILD_GROUPS_SPILL,
            "active_inline requires an inline child_groups_before count"
        );
        let parent_id = match parent_id {
            Some(parent) => {
                if (id.0 | parent.0) >= u32::MAX as usize {
                    panic_node_record_id_overflow();
                }
                PackedNodeId::from_bounded_u32(parent.0 as u32)
            }
            None => {
                if id.0 >= u32::MAX as usize {
                    panic_node_record_id_overflow();
                }
                PackedNodeId::NONE
            }
        };
        Self {
            id: id.0 as u32,
            parent_id,
            generation,
            child_groups_and_lifecycle: child_groups_before,
            source_id,
        }
    }

    pub(super) fn active(
        id: NodeId,
        parent_id: Option<NodeId>,
        generation: u32,
        child_groups_before: u32,
    ) -> Self {
        Self::with_lifecycle(
            id,
            parent_id,
            generation,
            NodeLifecycle::Active,
            child_groups_before,
        )
    }

    #[inline]
    pub(super) fn id(self) -> NodeId {
        NodeId(self.id as usize)
    }

    #[inline]
    pub(super) fn side_key(self) -> (u32, u32) {
        (self.id, self.generation)
    }

    #[inline]
    pub(super) fn source_id(self) -> u16 {
        self.source_id
    }

    #[inline]
    pub(super) fn set_source_id(&mut self, source_id: u16) {
        self.source_id = source_id;
    }

    #[inline]
    pub(super) fn has_spilled_source(self) -> bool {
        self.source_id == NODE_SOURCE_SPILL_ID
    }

    #[inline]
    pub(super) fn has_spilled_child_groups(self) -> bool {
        (self.child_groups_and_lifecycle & !NODE_RECORD_DETACHED_BIT)
            == NODE_RECORD_CHILD_GROUPS_SPILL
    }

    #[inline]
    pub(super) fn inline_child_groups_before(self) -> u16 {
        self.child_groups_and_lifecycle & !NODE_RECORD_DETACHED_BIT
    }

    #[inline]
    pub(super) fn lifecycle(self) -> NodeLifecycle {
        if (self.child_groups_and_lifecycle & NODE_RECORD_DETACHED_BIT) != 0 {
            NodeLifecycle::RetainedDetached
        } else {
            NodeLifecycle::Active
        }
    }

    #[inline]
    pub(super) fn set_lifecycle(&mut self, lifecycle: NodeLifecycle) {
        let preserved = self.child_groups_and_lifecycle & !NODE_RECORD_DETACHED_BIT;
        self.child_groups_and_lifecycle = match lifecycle {
            NodeLifecycle::Active => preserved,
            NodeLifecycle::RetainedDetached => preserved | NODE_RECORD_DETACHED_BIT,
        };
    }
}

#[cold]
#[inline(never)]
fn panic_node_record_id_overflow() -> ! {
    panic!("node id exceeds 32-bit packed range");
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ChildCursor {
    parent: AnchorId,
    index: usize,
}

impl ChildCursor {
    pub(crate) fn new(parent: AnchorId, index: usize) -> Self {
        Self { parent, index }
    }

    pub(crate) fn parent(self) -> AnchorId {
        self.parent
    }

    pub(crate) fn index(self) -> usize {
        self.index
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ActiveSubtreeRoot {
    anchor: AnchorId,
}

impl ActiveSubtreeRoot {
    pub(crate) fn new(anchor: AnchorId) -> Self {
        Self { anchor }
    }

    pub(crate) fn anchor(self) -> AnchorId {
        self.anchor
    }
}

pub(crate) const BRANCH_PATH_ROOT: Key = Key(0xcbf2_9ce4_8422_2325);

pub(crate) struct DetachedSubtree {
    pub(super) groups: Vec<DetachedGroup>,
    pub(super) group_side: GroupSideData,
    pub(super) source_origin: DetachedNodeSources,
    pub(super) payloads: Vec<PayloadRecord>,
    pub(super) nodes: Vec<NodeRecord>,
}

impl DetachedSubtree {
    #[cfg(test)]
    fn root(&self) -> &DetachedGroup {
        self.groups
            .first()
            .expect("detached subtree must contain a root group")
    }

    #[cfg(test)]
    pub(crate) fn root_key(&self) -> GroupKey {
        self.root().group_key()
    }

    pub(crate) fn root_key_checked(&self) -> Option<GroupKey> {
        self.groups.first().map(DetachedGroup::group_key)
    }

    #[cfg(test)]
    pub(crate) fn root_parent_anchor(&self) -> AnchorId {
        self.root().parent_anchor
    }

    pub(crate) fn root_parent_anchor_checked(&self) -> Option<AnchorId> {
        self.groups.first().map(|group| group.parent_anchor)
    }

    pub(crate) fn root_scope(&self) -> Option<&RecomposeScope> {
        self.groups.first().and_then(|group| group.scope.as_ref())
    }

    #[cfg(test)]
    pub(crate) fn node_ids_iter(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.iter().map(|node| node.id())
    }

    #[cfg(any(test, debug_assertions))]
    pub(crate) fn node_states(&self) -> impl Iterator<Item = (NodeId, NodeLifecycle)> + '_ {
        self.nodes.iter().map(|node| (node.id(), node.lifecycle()))
    }

    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn payload_count(&self) -> usize {
        self.payloads.len()
    }

    pub(crate) fn payload_anchors(&self) -> impl Iterator<Item = PayloadAnchor> + '_ {
        self.payloads.iter().map(PayloadRecord::anchor)
    }

    pub(crate) fn collect_root_nodes_into(&self, root_nodes: &mut Vec<NodeId>) {
        collect_root_node_ids_from_records_into(&self.nodes, root_nodes);
    }

    fn for_each_checked_root_record(
        &self,
        context: &'static str,
        visit: &mut dyn FnMut(&NodeRecord),
    ) {
        let mut found = false;
        for node in root_node_records(&self.nodes) {
            found = true;
            visit(node);
        }
        if !found && !self.nodes.is_empty() {
            log::error!(
                "detached subtree nodes did not expose root metadata during {context}; falling back to every detached node"
            );
            for node in &self.nodes {
                visit(node);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn collect_checked_root_nodes(
        &self,
        context: &'static str,
    ) -> SmallVec<[NodeId; 8]> {
        let mut roots = SmallVec::new();
        self.for_each_checked_root_record(context, &mut |node| roots.push(node.id()));
        roots
    }

    pub(crate) fn for_each_disposal_root(&self, mut visit: impl FnMut(super::PendingNodeDisposal)) {
        if self.nodes.is_empty() {
            return;
        }
        let mut found = false;
        for node in root_node_records(&self.nodes) {
            found = true;
            visit(super::PendingNodeDisposal::new(node.id(), node.generation));
        }
        if !found {
            for node in &self.nodes {
                visit(super::PendingNodeDisposal::new(node.id(), node.generation));
            }
        }
    }

    pub(crate) fn try_for_each_checked_disposal_root(
        &self,
        context: &'static str,
        mut visit: impl FnMut(super::PendingNodeDisposal) -> Result<(), crate::NodeError>,
    ) -> Result<(), crate::NodeError> {
        if self.nodes.is_empty() {
            return Ok(());
        }
        let mut found = false;
        for node in root_node_records(&self.nodes) {
            found = true;
            visit(super::PendingNodeDisposal::new(node.id(), node.generation))?;
        }
        if !found {
            log::error!(
                "detached subtree nodes did not expose root metadata during {context}; falling back to every detached node"
            );
            for node in &self.nodes {
                visit(super::PendingNodeDisposal::new(node.id(), node.generation))?;
            }
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn collect_remaining_disposal_roots_rev(
        &self,
        failed_index: usize,
        failed_root: super::PendingNodeDisposal,
    ) -> Vec<super::PendingNodeDisposal> {
        let mut rest = Vec::new();
        let mut index = 0usize;
        self.for_each_checked_root_record("immediate disposal", &mut |node| {
            if index == failed_index {
                rest.push(failed_root);
            } else if index > failed_index {
                rest.push(super::PendingNodeDisposal::new(node.id(), node.generation));
            }
            index += 1;
        });
        rest.reverse();
        rest
    }

    pub(crate) fn append_disposal_roots(&self, roots: &mut Vec<super::PendingNodeDisposal>) {
        self.for_each_checked_root_record("host disposal", &mut |node| {
            roots.push(super::PendingNodeDisposal::new(node.id(), node.generation));
        });
    }

    pub(crate) fn group_count(&self) -> usize {
        self.groups.len()
    }

    pub(crate) fn scopes(&self) -> impl Iterator<Item = &RecomposeScope> + '_ {
        self.groups.iter().filter_map(|group| group.scope.as_ref())
    }

    pub(crate) fn scope_count(&self) -> usize {
        self.scopes().count()
    }

    pub(crate) fn anchor_count(&self) -> usize {
        self.groups.len()
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.groups.capacity() * size_of::<DetachedGroup>()
            + self.payloads.capacity() * size_of::<PayloadRecord>()
            + self.nodes.capacity() * size_of::<NodeRecord>()
    }

    pub(crate) fn group_anchors(&self) -> impl Iterator<Item = AnchorId> + '_ {
        self.groups.iter().map(|group| group.anchor)
    }

    pub(crate) fn mark_nodes_retained_detached(&mut self) {
        self.set_node_lifecycle(NodeLifecycle::RetainedDetached);
    }

    pub(crate) fn set_root_nodes_parent(&mut self, parent: Option<NodeId>) {
        let mut roots = Vec::new();
        self.collect_root_nodes_into(&mut roots);
        for node in self
            .nodes
            .iter_mut()
            .filter(|node| roots.contains(&node.id()))
        {
            node.parent_id = PackedNodeId::from(parent);
        }
    }

    pub(crate) fn mark_nodes_active(&mut self) {
        self.set_node_lifecycle(NodeLifecycle::Active);
    }

    pub(crate) fn first_node_lifecycle_mismatch(
        &self,
        expected: NodeLifecycle,
    ) -> Option<(NodeId, NodeLifecycle)> {
        self.nodes
            .iter()
            .find(|node| node.lifecycle() != expected)
            .map(|node| (node.id(), node.lifecycle()))
    }

    fn set_node_lifecycle(&mut self, lifecycle: NodeLifecycle) {
        for node in &mut self.nodes {
            node.set_lifecycle(lifecycle);
        }
    }

    pub(crate) fn contains_movable_group(&self) -> bool {
        self.groups
            .iter()
            .any(|group| group.group_key().is_movable())
    }

    pub(crate) fn drain_payload_drops(&mut self) -> impl Iterator<Item = DeferredDrop> + '_ {
        self.payloads
            .drain(..)
            .map(PayloadRecord::into_deferred_drop)
    }

    pub(crate) fn into_payload_drops(self) -> impl Iterator<Item = DeferredDrop> {
        self.payloads
            .into_iter()
            .map(PayloadRecord::into_deferred_drop)
    }
}

pub(crate) struct FinishGroupResult {
    pub(crate) detached_children: Vec<DetachedSubtree>,
    pub(crate) direct_nodes: Vec<super::PendingNodeDisposal>,
    pub(crate) root_nodes: RootNodeIds,
    pub(crate) was_skipped: bool,
}

impl FinishGroupResult {
    pub(in crate::slot) fn empty() -> Self {
        Self {
            detached_children: Vec::new(),
            direct_nodes: Vec::new(),
            root_nodes: RootNodeIds::new(),
            was_skipped: false,
        }
    }
}

impl PayloadRecord {
    pub(super) fn new(
        anchor: PayloadAnchor,
        payload_type: &'static PayloadType,
        source: Key,
        kind: PayloadKind,
        value: super::PayloadValue,
    ) -> Self {
        debug_assert!(
            anchor.generation <= PayloadAnchor::MAX_GENERATION,
            "payload anchor generation exceeds 29-bit packed range"
        );
        Self {
            anchor_id: anchor.id,
            anchor_gen_and_kind: (anchor.generation & PAYLOAD_GENERATION_MASK)
                | (kind.to_bits() << PAYLOAD_KIND_SHIFT),
            payload_type,
            source,
            value,
        }
    }

    #[inline]
    pub(super) fn anchor(&self) -> PayloadAnchor {
        PayloadAnchor {
            id: self.anchor_id,
            generation: self.anchor_gen_and_kind & PAYLOAD_GENERATION_MASK,
        }
    }

    #[inline]
    pub(super) fn set_anchor(&mut self, anchor: PayloadAnchor) {
        debug_assert!(
            anchor.generation <= PayloadAnchor::MAX_GENERATION,
            "payload anchor generation exceeds 29-bit packed range"
        );
        self.anchor_id = anchor.id;
        self.anchor_gen_and_kind = (self.anchor_gen_and_kind & !PAYLOAD_GENERATION_MASK)
            | (anchor.generation & PAYLOAD_GENERATION_MASK);
    }

    #[inline]
    pub(super) fn kind(&self) -> PayloadKind {
        PayloadKind::from_bits(self.anchor_gen_and_kind >> PAYLOAD_KIND_SHIFT)
    }

    #[inline]
    pub(super) fn set_kind(&mut self, kind: PayloadKind) {
        self.anchor_gen_and_kind = (self.anchor_gen_and_kind & PAYLOAD_GENERATION_MASK)
            | (kind.to_bits() << PAYLOAD_KIND_SHIFT);
    }

    pub(crate) fn into_deferred_drop(self) -> DeferredDrop {
        DeferredDrop::payload(self.value.into_boxed())
    }
}

/// Records this many or fewer find a node's parent among them by scanning
/// them, which costs less than hashing their ids into a set.
const ROOT_SCAN_LIMIT: usize = 32;

/// The ids of the records in `nodes` whose parent is not among them, in
/// order.
pub(in crate::slot) fn root_node_ids(nodes: &[NodeRecord]) -> impl Iterator<Item = NodeId> + '_ {
    root_node_records(nodes).map(|node| node.id())
}

fn root_node_records(nodes: &[NodeRecord]) -> impl Iterator<Item = &NodeRecord> {
    let hashed: Option<HashSet<NodeId>> =
        (nodes.len() > ROOT_SCAN_LIMIT).then(|| nodes.iter().map(|node| node.id()).collect());
    nodes.iter().filter(move |node| {
        node.parent_id.get().is_none_or(|parent_id| match &hashed {
            Some(ids) => !ids.contains(&parent_id),
            None => nodes.iter().all(|other| other.id() != parent_id),
        })
    })
}

pub(in crate::slot) fn collect_root_node_ids_from_records_into(
    nodes: &[NodeRecord],
    root_nodes: &mut Vec<NodeId>,
) {
    root_nodes.clear();
    root_nodes.extend(root_node_ids(nodes));
}
