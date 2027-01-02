// Simple leaf nodes owned directly by their parent record: their draws and text
// sit in the parent's existing item span, while this side table records each
// owned leaf's node identity, placement, size and sub-span for lookup, bounds,
// rigid snapping and incremental updates.

use std::{mem::size_of, ops::Range};

use cranpose_core::{NodeId, RecordId, RecordRef, collections::growth_slack::GrowthSlack};
use cranpose_ui::{Point, Rect, Size};

use super::{
    Item, RecordEvent, RecordKind, SceneStore, Span, SpanPool, node_records::LookupTarget,
};
use crate::graph::TextPrimitiveNode;

const LEN_MASK: u16 = 0x3FFF;
const PIXEL_SENSITIVE_BIT: u16 = 1 << 14;
const CONTAINED_BIT: u16 = 1 << 15;
const DENSE_ROW_RESERVE_THRESHOLD: usize = 1024;

/// A simple leaf node whose draws and text live directly in its parent record's
/// item span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnedLeaf {
    node: u32,
    origin: [f32; 2],
    size: [f32; 2],
    item_start: u16,
    len_flags: u16,
}

const _: () = assert!(
    size_of::<OwnedLeaf>() == 24,
    "an owned leaf entry stays compact at 24 bytes"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnedLeafFlags {
    pub(crate) pixel_sensitive: bool,
    pub(crate) contained: bool,
}

impl OwnedLeaf {
    pub(crate) fn new(
        node: NodeId,
        origin: Point,
        size: Size,
        item_start: usize,
        item_len: usize,
        flags: OwnedLeafFlags,
    ) -> Option<Self> {
        let node = u32::try_from(node.0).ok()?;
        let item_start = u16::try_from(item_start).ok()?;
        let len = u16::try_from(item_len)
            .ok()
            .filter(|&len| len <= LEN_MASK)?;
        let mut len_flags = len;
        if flags.pixel_sensitive {
            len_flags |= PIXEL_SENSITIVE_BIT;
        }
        if flags.contained {
            len_flags |= CONTAINED_BIT;
        }
        Some(Self {
            node,
            origin: [origin.x, origin.y],
            size: [size.width, size.height],
            item_start,
            len_flags,
        })
    }

    pub(crate) fn relocated(
        self,
        origin: Point,
        item_start: usize,
        item_len: usize,
    ) -> Option<Self> {
        Self::new(
            self.node_id(),
            origin,
            self.size(),
            item_start,
            item_len,
            OwnedLeafFlags {
                pixel_sensitive: self.pixel_sensitive(),
                contained: self.draws_within_bounds(),
            },
        )
    }

    pub(crate) fn with_origin(self, origin: Point) -> Self {
        Self {
            origin: [origin.x, origin.y],
            ..self
        }
    }

    pub(crate) fn shifted(self, delta: isize) -> Option<Self> {
        let start = (self.item_start as isize).checked_add(delta)?;
        let item_start = u16::try_from(start).ok()?;
        Some(Self { item_start, ..self })
    }

    /// The layout node this owned leaf draws for.
    #[inline]
    pub fn node_id(self) -> NodeId {
        NodeId(self.node as usize)
    }

    /// Where layout placed the leaf within its parent's content.
    #[inline]
    pub fn origin(self) -> Point {
        Point::new(self.origin[0], self.origin[1])
    }

    /// The leaf's layout size.
    #[inline]
    pub fn size(self) -> Size {
        Size::new(self.size[0], self.size[1])
    }

    /// The leaf's local rectangle from `(0, 0)`.
    #[inline]
    pub fn node_rect(self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: self.size[0],
            height: self.size[1],
        }
    }

    /// The leaf's bounds in its parent's coordinate space.
    #[inline]
    pub fn bounds_in_parent(self) -> Rect {
        Rect {
            x: self.origin[0],
            y: self.origin[1],
            width: self.size[0],
            height: self.size[1],
        }
    }

    /// Index of the leaf's first item in its parent record's item span.
    #[inline]
    pub fn item_start(self) -> usize {
        usize::from(self.item_start)
    }

    /// Number of contiguous items the leaf owns in its parent record's item span.
    #[inline]
    pub fn item_len(self) -> usize {
        usize::from(self.len_flags & LEN_MASK)
    }

    /// Range of items the leaf owns in its parent record's item span.
    #[inline]
    pub fn item_range(self) -> Range<usize> {
        let start = self.item_start();
        start..start + self.item_len()
    }

    /// Whether any item of this leaf requires pixel-grid snapping (text or image).
    #[inline]
    pub fn pixel_sensitive(self) -> bool {
        (self.len_flags & PIXEL_SENSITIVE_BIT) != 0
    }

    /// Whether every item of this leaf draws within its inflated layout bounds.
    #[inline]
    pub fn draws_within_bounds(self) -> bool {
        (self.len_flags & CONTAINED_BIT) != 0
    }
}

// A generation-checked handle to a simple leaf owned directly in its parent's
// item span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnedLeafRef {
    pub(crate) parent: RecordRef,
    pub(crate) slot: u32,
    pub(crate) span_gen: u16,
}

// Where a layout node currently lives in a `SceneStore`: either its own record
// row or a generation-checked slot in its parent record's owned-leaf span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeLocation {
    Record(RecordId),
    OwnedLeaf(OwnedLeafRef),
}

// What the store draws a layout node as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawnAs {
    // With no node beneath it: a leaf record or an owned leaf.
    Leaf,
    // A record that may hold others, in the record `parent`.
    Container { parent: RecordId },
}

#[derive(Clone, Copy, Default)]
struct ParentLeaves {
    start: u32,
    len: u16,
    generation: u16,
}

const _: () = assert!(size_of::<ParentLeaves>() == 8, "ParentLeaves stays 8 B");

impl ParentLeaves {
    #[inline]
    fn span(self) -> Span {
        Span::from_raw(self.start, u32::from(self.len))
    }

    #[inline]
    fn set_span(&mut self, span: Span) {
        self.start = span.start();
        self.len = u16::try_from(span.len()).expect("owned leaf count per parent fits in u16");
    }
}

#[derive(Clone, Default)]
pub(super) struct OwnedLeaves {
    rows: Vec<ParentLeaves>,
    pool: SpanPool<OwnedLeaf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SpanGeneration {
    Keep,
    Bump,
}

impl OwnedLeaves {
    // Makes room for the nodes of a fresh scene that get no record of their
    // own.
    pub(super) fn reserve(&mut self, leaves: usize) {
        self.pool.reserve_items(leaves);
    }

    #[inline]
    pub(super) fn slice(&self, parent: RecordId) -> &[OwnedLeaf] {
        match self.rows.get(parent.index()) {
            Some(row) if row.len > 0 => self.pool.span(row.span()),
            _ => &[],
        }
    }

    #[inline]
    pub(super) fn has_leaves(&self, parent: RecordId) -> bool {
        self.rows.get(parent.index()).is_some_and(|row| row.len > 0)
    }

    #[inline]
    pub(super) fn generation(&self, parent: RecordId) -> u16 {
        self.rows
            .get(parent.index())
            .map_or(0, |row| row.generation)
    }

    pub(super) fn write(
        &mut self,
        parent: RecordId,
        leaves: &[OwnedLeaf],
        generation: SpanGeneration,
        row_capacity_hint: usize,
    ) {
        let index = parent.index();
        if leaves.is_empty() {
            if let Some(row) = self.rows.get_mut(index)
                && row.len > 0
            {
                self.pool.free_span(row.span());
                row.start = 0;
                row.len = 0;
                if generation == SpanGeneration::Bump {
                    row.generation = row.generation.wrapping_add(1);
                }
            }
            return;
        }
        if index >= self.rows.len() {
            if index >= DENSE_ROW_RESERVE_THRESHOLD && self.rows.capacity() < row_capacity_hint {
                self.rows
                    .reserve_exact(row_capacity_hint.saturating_sub(self.rows.len()));
            }
            self.rows.resize(index + 1, ParentLeaves::default());
        }
        let row = &mut self.rows[index];
        let written = self.pool.write(row.span(), leaves);
        row.set_span(written);
        if generation == SpanGeneration::Bump {
            row.generation = row.generation.wrapping_add(1);
        }
    }

    pub(super) fn update_slot(&mut self, parent: RecordId, slot: usize, leaf: OwnedLeaf) {
        let row = &self.rows[parent.index()];
        self.pool.span_mut(row.span())[slot] = leaf;
    }

    pub(super) fn slice_mut(&mut self, parent: RecordId) -> &mut [OwnedLeaf] {
        match self.rows.get(parent.index()) {
            Some(row) if row.len > 0 => self.pool.span_mut(row.span()),
            _ => &mut [],
        }
    }

    pub(super) fn clear_row(&mut self, parent: RecordId) {
        if let Some(row) = self.rows.get_mut(parent.index())
            && row.len > 0
        {
            self.pool.free_span(row.span());
            row.start = 0;
            row.len = 0;
            row.generation = row.generation.wrapping_add(1);
        }
    }

    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.pool.clear();
    }

    pub(super) fn cut_rows(&mut self, keep: usize) {
        if self.rows.len() > keep {
            super::growth_slack::cut_rows(&mut self.rows, keep);
        }
    }

    pub(super) fn trim(&mut self) {
        while matches!(self.rows.last(), Some(row) if row.len == 0 && row.generation == 0) {
            self.rows.pop();
        }
        self.pool.pack_mapped(
            self.rows.iter_mut(),
            |row| row.span(),
            ParentLeaves::set_span,
        );
        self.rows.trim_growth_slack();
        self.pool.trim_growth_slack();
    }

    pub(super) fn max_span_len(&self) -> usize {
        self.rows
            .iter()
            .map(|row| usize::from(row.len))
            .max()
            .unwrap_or(0)
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.rows.capacity() * size_of::<ParentLeaves>() + self.pool.heap_bytes()
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "owned leaf storage lives in its own module to keep store.rs concise"
)]
impl SceneStore {
    // Snapshots `parent`'s own-draw marks before an edit of its owned leaf
    // `slot` alone, which spares the update's end a look at its other draws.
    #[inline]
    fn prepare_leaf_redraw(&mut self, _parent: RecordId, _slot: usize) {
        #[cfg(feature = "window-damage")]
        super::own_marks::ensure_leaf_baseline(self, _parent, _slot);
    }

    // The text of `item`, which the owned leaf `slot` of `parent` draws.
    #[inline]
    pub(crate) fn leaf_text_mut(
        &mut self,
        parent: RecordId,
        slot: usize,
        item: Item,
    ) -> &mut TextPrimitiveNode {
        self.prepare_leaf_redraw(parent, slot);
        &mut self.texts[item.index()]
    }

    // Locates `node`: either its own record row or a generation-checked slot in
    // its parent record's owned-leaf span.
    #[inline]
    pub(crate) fn locate(&self, node: NodeId) -> Option<NodeLocation> {
        match self.node_records.slot(node)? {
            LookupTarget::Record(record) => Some(NodeLocation::Record(record)),
            LookupTarget::Owned { parent, slot } => {
                let leaf = self.owned_leaves.slice(parent).get(slot as usize)?;
                if leaf.node_id() != node {
                    return None;
                }
                Some(NodeLocation::OwnedLeaf(OwnedLeafRef {
                    parent: self.record_ref(parent),
                    slot,
                    span_gen: self.owned_leaves.generation(parent),
                }))
            }
        }
    }

    // `None` for a node the store does not draw and for the root's.
    #[inline]
    pub(crate) fn drawn_as(&self, node: NodeId) -> Option<DrawnAs> {
        match self.node_records.slot(node)? {
            LookupTarget::Owned { .. } => Some(DrawnAs::Leaf),
            LookupTarget::Record(record) => {
                let row = &self.tree[record.index()];
                if row.kind == RecordKind::Leaf {
                    return Some(DrawnAs::Leaf);
                }
                row.parent.map(|parent| DrawnAs::Container { parent })
            }
        }
    }

    // Whether the store currently draws `node`, either as its own record or as
    // a simple leaf owned by its parent. Out of line: a caller that wants no
    // more than the answer holds no copy of the search.
    #[inline(never)]
    pub(crate) fn has_node(&self, node: NodeId) -> bool {
        self.locate(node).is_some()
    }

    // The node whose record holds the records or owned leaf of `node`: the one
    // to draw again for `node` to leave. `None` when `node` is not drawn or is
    // the root.
    pub(crate) fn drawn_parent(&self, node: NodeId) -> Option<NodeId> {
        let mut record = match self.locate(node)? {
            NodeLocation::Record(record) => self.parent(record)?,
            NodeLocation::OwnedLeaf(leaf) => leaf.parent.id,
        };
        loop {
            if let Some(parent) = self.node(record)
                && parent != node
            {
                return Some(parent);
            }
            record = self.parent(record)?;
        }
    }

    // Resolves a generation-checked owned-leaf handle to its live parent, slot
    // and entry.
    pub(crate) fn resolve_owned(&self, held: OwnedLeafRef) -> Option<(RecordId, usize, OwnedLeaf)> {
        let parent = self.resolve(held.parent)?;
        if self.owned_leaves.generation(parent) != held.span_gen {
            return None;
        }
        let slot = held.slot as usize;
        let leaf = *self.owned_leaves.slice(parent).get(slot)?;
        Some((parent, slot, leaf))
    }

    // The simple leaves owned directly by `parent`, sorted by `item_start`.
    #[inline]
    pub(crate) fn owned_leaves(&self, parent: RecordId) -> &[OwnedLeaf] {
        self.owned_leaves.slice(parent)
    }

    fn write_and_claim_owned_leaves(
        &mut self,
        parent: RecordId,
        leaves: &[OwnedLeaf],
        generation: SpanGeneration,
    ) {
        self.owned_leaves
            .write(parent, leaves, generation, self.tree.capacity());
        for (slot, leaf) in leaves.iter().enumerate() {
            self.node_records.claim_owned(
                parent,
                u32::try_from(slot).expect("fewer than 2^32 owned leaves in one parent"),
                leaf.node_id(),
            );
        }
        #[cfg(feature = "window-damage")]
        self.tree[parent.index()].states.invalidate_own();
        super::facts::forget_own(self, parent.index());
    }

    // Writes the owned leaves of `parent` after a full build or rewrite of
    // `parent`, releasing any prior owned leaves no longer present and claiming
    // the new ones.
    // Writes items and owned leaves for a newly inserted record whose items,
    // owned leaves and facts are still empty and whose revision matches `self.update`.
    pub(crate) fn write_fresh_items_and_leaves(
        &mut self,
        id: RecordId,
        items: &[Item],
        leaves: &[OwnedLeaf],
    ) {
        let index = id.index();
        debug_assert_eq!(self.tree[index].items.len(), 0, "fresh record has no items");
        debug_assert!(
            !self.owned_leaves.has_leaves(id),
            "fresh record has no owned leaves"
        );
        if !items.is_empty() {
            self.tree[index].items = self.items.write(Span::default(), items);
        }
        if !leaves.is_empty() {
            self.owned_leaves
                .write(id, leaves, SpanGeneration::Keep, self.tree.capacity());
            for (slot, leaf) in leaves.iter().enumerate() {
                self.node_records.claim_owned(
                    id,
                    u32::try_from(slot).expect("fewer than 2^32 owned leaves in one parent"),
                    leaf.node_id(),
                );
            }
        }
    }

    pub(crate) fn write_owned_leaves(&mut self, parent: RecordId, leaves: &[OwnedLeaf]) {
        if leaves.is_empty() && !self.owned_leaves.has_leaves(parent) {
            return;
        }
        if self.owned_leaves.has_leaves(parent) {
            self.release_parent_owned_leaves(parent);
        }
        self.write_and_claim_owned_leaves(parent, leaves, SpanGeneration::Keep);
    }

    // Replaces `parent`'s owned leaves after a translate pass: leaves in
    // `leaves` stay claimed (with updated slot indices), and old owned leaves
    // not present in `leaves` are released and logged as left. Returns whether
    // `parent`'s owned-leaf span changed.
    pub(crate) fn replace_owned_leaves(
        &mut self,
        parent: RecordId,
        leaves: &[OwnedLeaf],
        leaving_nodes: &[NodeId],
    ) -> bool {
        if leaving_nodes.is_empty() && self.owned_leaves.slice(parent) == leaves {
            return false;
        }
        self.prepare_own_redraw(parent);
        let update = self.update();
        let wants_leave = self.journal.wants(RecordEvent::Removed, update);
        for &node in leaving_nodes {
            self.node_records.release_owned(parent, node);
            if wants_leave {
                self.journal.log_left_node(update, node);
            }
        }
        self.write_and_claim_owned_leaves(parent, leaves, SpanGeneration::Bump);
        true
    }

    // Updates metadata of one owned leaf in place without changing slot layout.
    pub(crate) fn update_owned_leaf(&mut self, parent: RecordId, slot: usize, leaf: OwnedLeaf) {
        self.prepare_leaf_redraw(parent, slot);
        self.owned_leaves.update_slot(parent, slot, leaf);
    }

    // Updates the metadata of an owned leaf whose text [`Self::leaf_text_mut`]
    // handed out just before.
    pub(crate) fn update_retexted_leaf(&mut self, parent: RecordId, slot: usize, leaf: OwnedLeaf) {
        self.owned_leaves.update_slot(parent, slot, leaf);
    }

    // Shifts every owned leaf's `item_start` in `parent` by `delta` after
    // `parent`'s own draws before children changed length. Returns `false` if
    // any start would overflow `u16`.
    pub(crate) fn shift_owned_leaf_starts(&mut self, parent: RecordId, delta: isize) -> bool {
        if delta == 0 || !self.owned_leaves.has_leaves(parent) {
            return true;
        }
        let leaves = self.owned_leaves.slice_mut(parent);
        if leaves.iter().any(|leaf| leaf.shifted(delta).is_none()) {
            return false;
        }
        for leaf in leaves {
            *leaf = leaf.shifted(delta).expect("checked above");
        }
        super::facts::forget_own(self, parent.index());
        true
    }

    // Overwrites the items of owned leaf `slot` in `parent` in place when the
    // new item slice has the same length as the existing sub-span.
    pub(crate) fn replace_owned_leaf_items_in_place(
        &mut self,
        parent: RecordId,
        slot: usize,
        new_items: &[Item],
        new_leaf: OwnedLeaf,
    ) {
        self.prepare_leaf_redraw(parent, slot);
        let range = self.owned_leaves.slice(parent)[slot].item_range();
        debug_assert_eq!(
            range.len(),
            new_items.len(),
            "in-place owned leaf replacement keeps item length"
        );
        let span = self.tree[parent.index()].items;
        SpanPool::write_into(&mut self.items.span_mut(span)[range], new_items);
        self.owned_leaves.update_slot(parent, slot, new_leaf);
        super::facts::forget_own(self, parent.index());
    }

    // Releases every owned leaf of `parent`, logging left nodes to the journal
    // and clearing the parent's owned-leaf span.
    pub(super) fn release_parent_owned_leaves(&mut self, parent: RecordId) {
        if !self.owned_leaves.has_leaves(parent) {
            return;
        }
        let update = self.update();
        let wants_leave = self.journal.wants(RecordEvent::Removed, update);
        for leaf in self.owned_leaves.slice(parent) {
            let node = leaf.node_id();
            self.node_records.release_owned(parent, node);
            if wants_leave {
                self.journal.log_left_node(update, node);
            }
        }
        self.owned_leaves.clear_row(parent);
    }

    // The owned leaf nodes that left the store after `read`.
    pub(crate) fn left_owned_nodes_since(
        &self,
        read: Option<super::SceneVersion>,
    ) -> &[(cranpose_core::SceneUpdate, u32)] {
        let Some(read) = read.filter(|read| read.store == self.id()) else {
            return &[];
        };
        self.journal.left_nodes_since(read.update(), self.update())
    }
}
