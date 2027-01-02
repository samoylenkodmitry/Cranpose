// The records a renderer draws: a tree of layout nodes' layers, wrappers,
// draw groups and leaves, each a row of fixed-size records with its items in
// one span, its other properties and its draws in side arenas.

use std::{
    rc::Rc,
    sync::atomic::{AtomicU16, Ordering},
};

use cranpose_core::{NodeId, RecordId, RecordRef, SceneUpdate, StoreId};
use cranpose_ui::{GraphicsLayer, Rect};
use cranpose_ui_graphics::CommandRecording;

use super::{
    ChildOrder, ChunkedSlab, Facts, GeoRecord, HashCache, Item, ItemKind, ItemLists, Journal,
    JournalEntry, JournalRead, LayerProps, LayerRef, NodeRecords, OwnedLeaves, Reach, RecordEvent,
    RecordEvents, RecordFlags, RecordKind, RecordNode, RecordSeed, RowStates, ShapeChunks,
    ShapeRun, Slab, SolidFill, Span, SpanPool, TreeRecord, WarmRecord, recordings::Recordings,
};
#[cfg(feature = "window-damage")]
use super::{ReachState, own_marks};
#[cfg(feature = "layer-tree")]
use crate::graph::LayerNode;
use crate::graph::{
    DrawCommandId, DrawPrimitiveNode, DrawRunNode, ProjectiveTransform, TextPrimitiveNode,
};

/// The scene a renderer draws and the hit targets come from.
pub struct SceneStore {
    // The store's identity among the renderers' stores.
    id: StoreId,
    pub(super) tree: Vec<TreeRecord>,
    pub(super) geo: Vec<GeoRecord>,
    pub(super) warm: Vec<WarmRecord>,
    pub(super) rare_content_offsets: cranpose_ui_graphics::FxHashMap<u32, [f32; 2]>,
    pub(super) sides: Slab<super::SideRecord>,
    pub(super) generations: Vec<u32>,
    // The generation a new row starts at: past every one a cleared store
    // or a cut row gave out.
    pub(super) generation_floor: u32,
    pub(super) free_rows: Vec<u32>,
    pub(super) items: SpanPool<Item>,
    pub(super) owned_leaves: OwnedLeaves,
    #[cfg(feature = "window-damage")]
    pub(super) marks: own_marks::Marks,
    pub(super) props: Slab<LayerProps>,
    pub(super) graphics_layers: Slab<GraphicsLayer>,
    // How many of `graphics_layers` lie in 3D.
    pub(super) space_layers: u32,
    pub(super) transforms: Slab<ProjectiveTransform>,
    pub(super) draws: Slab<DrawPrimitiveNode>,
    pub(super) texts: ChunkedSlab<TextPrimitiveNode>,
    pub(super) runs: Slab<DrawRunNode>,
    pub(super) solid_fills: ChunkedSlab<SolidFill>,
    pub(super) shape_runs: ChunkedSlab<ShapeRun>,
    pub(super) shape_chunks: ShapeChunks,
    pub(super) hashes: HashCache,
    pub(super) facts: Facts,
    pub(super) node_records: NodeRecords,
    pub(crate) lists: ItemLists,
    root: Option<RecordId>,
    update: SceneUpdate,
    pub(super) journal: Journal,
    pub(super) order: ChildOrder,
    pub(crate) recordings: Recordings,
    pub(crate) window_followers: super::window_followers::WindowFollowers,
}

/// One state of one store: what it held after one of its updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneVersion {
    pub(super) store: StoreId,
    update: SceneUpdate,
}

impl SceneVersion {
    /// The update the store had made.
    pub fn update(self) -> SceneUpdate {
        self.update
    }
}

fn next_store_id() -> StoreId {
    static NEXT: AtomicU16 = AtomicU16::new(1);
    loop {
        if let Some(id) = StoreId::new(NEXT.fetch_add(1, Ordering::Relaxed)) {
            return id;
        }
    }
}

impl Default for SceneStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::new_following(RecordEvents::NONE)
    }
    #[inline]
    pub(crate) fn new_following(events: RecordEvents) -> Self {
        Self {
            id: next_store_id(),
            tree: Vec::new(),
            geo: Vec::new(),
            warm: Vec::new(),
            rare_content_offsets: Default::default(),
            sides: Slab::default(),
            generations: Vec::new(),
            generation_floor: 0,
            free_rows: Vec::new(),
            items: SpanPool::default(),
            owned_leaves: OwnedLeaves::default(),
            #[cfg(feature = "window-damage")]
            marks: own_marks::Marks::tracking(Journal::events_want_redrawn_reach(events)),
            props: Slab::default(),
            graphics_layers: Slab::default(),
            space_layers: 0,
            transforms: Slab::default(),
            draws: Slab::default(),
            texts: Slab::default(),
            runs: Slab::default(),
            solid_fills: Slab::default(),
            shape_runs: Slab::default(),
            shape_chunks: ShapeChunks::default(),
            hashes: HashCache::default(),
            facts: Facts::default(),
            node_records: NodeRecords::default(),
            lists: ItemLists::default(),
            root: None,
            update: SceneUpdate::default(),
            journal: Journal::following(events),
            order: ChildOrder::default(),
            recordings: Recordings::default(),
            window_followers: Default::default(),
        }
    }

    /// The store's identity among the renderers' stores.
    #[inline]
    pub fn id(&self) -> StoreId {
        self.id
    }

    /// The store's identity and latest update.
    pub fn version(&self) -> SceneVersion {
        SceneVersion {
            store: self.id,
            update: self.update,
        }
    }

    /// The root record, `None` before the first build.
    pub fn root(&self) -> Option<RecordId> {
        self.root
    }

    /// The latest scene update.
    pub fn update(&self) -> SceneUpdate {
        self.update
    }

    /// Starts a scene update and returns its number.
    pub fn begin_update(&mut self) -> SceneUpdate {
        self.recordings.begin_update();
        self.update = self.update.next();
        self.begin_shapes_update(self.update);
        self.journal.begin(self.update, self.tree.len());
        #[cfg(feature = "window-damage")]
        {
            self.marks.tracks_redrawn_reach = self.journal.wants_redrawn_reach(self.update);
        }
        self.update
    }

    /// Whether `id` changed itself or moved in the latest `updates` updates.
    #[inline]
    pub fn changed_within(&self, id: RecordId, updates: u32) -> bool {
        let row = &self.tree[id.index()];
        self.update.since(row.content_rev) < updates || self.update.since(row.place_rev) < updates
    }

    // Lists the record at `index` among those the update changed, unless a
    // stamp of the update shows it listed.
    #[inline]
    fn touch(&mut self, index: usize) {
        let tree = &self.tree[index];
        if self.journal.follows_stamps()
            && tree.content_rev != self.update
            && tree.place_rev != self.update
        {
            self.journal.stamp(RecordRef {
                id: RecordId::from_index(index).expect("a row is a record"),
                generation: self.generations[index],
            });
        }
    }

    /// Keeps the changes of the kinds in `events` for the store's readers
    /// from the next update on, in place of those it kept.
    pub fn follow(&mut self, events: RecordEvents) {
        if self.journal.followed() != events {
            self.journal.follow(events);
            #[cfg(feature = "window-damage")]
            {
                self.marks.tracks_redrawn_reach = self.journal.wants_redrawn_reach(self.update);
            }
        }
    }

    // Snapshots `id`'s pre-mutation own-draw marks before its first mutation.
    #[inline]
    pub(super) fn prepare_own_redraw(&mut self, _id: RecordId) {
        #[cfg(feature = "window-damage")]
        own_marks::ensure_baseline(self, _id);
    }

    // Snapshots `parent`'s own-draw marks before an edit of its owned leaf
    // `slot` alone, which spares the update's end a look at its other draws.
    #[inline]
    pub(super) fn prepare_leaf_redraw(&mut self, _parent: RecordId, _slot: usize) {
        #[cfg(feature = "window-damage")]
        own_marks::ensure_leaf_baseline(self, _parent, _slot);
    }

    /// The changes of the store's records in the updates after `read`, the
    /// version of the store a reader read last. Lost for no version, a
    /// version of another store or one older than the store keeps.
    pub fn changes_since(&self, read: Option<SceneVersion>) -> JournalRead<'_> {
        match read {
            Some(read) if read.store == self.id => self.journal.since(read.update, self.update),
            _ => JournalRead::Lost,
        }
    }

    /// The records the updates after `read` made, changed or moved, while
    /// the store follows [`RecordEvents::STAMPS`]; a record may come more
    /// than once. `None` for no version, a version of another store or one
    /// older than the store keeps, or when an update stamped more records
    /// than the store keeps.
    pub fn stamps_since(&self, read: Option<SceneVersion>) -> Option<&[RecordRef]> {
        let read = read.filter(|read| read.store == self.id)?;
        self.journal.stamps_since(read.update, self.update)
    }

    /// Whether an update after `read`, the version of the store a reader
    /// read last, changed a record. True for no version, a version of
    /// another store or one the store was cleared after.
    pub fn changed_since(&self, read: Option<SceneVersion>) -> bool {
        match read {
            Some(read) if read.store == self.id => self.journal.changed_since(read.update),
            _ => true,
        }
    }

    // Notes the change of `event` for `id` and logs it as the record is
    // now, when a reader follows it.
    #[inline]
    pub(super) fn log(&mut self, event: RecordEvent, id: RecordId) {
        self.journal.note_change(self.update);
        if self.journal.wants(event, self.update) {
            self.log_entry(event, id);
        }
    }

    fn log_entry(&mut self, event: RecordEvent, id: RecordId) {
        let index = id.index();
        self.journal.log(JournalEntry {
            update: self.update,
            event,
            record: RecordRef {
                id,
                generation: self.generations[index],
            },
            parent: self.tree[index].parent.map(|parent| RecordRef {
                id: parent,
                generation: self.generations[parent.index()],
            }),
            node: self.warm[index].node.map(RecordNode::id),
        });
    }

    /// Ends the update in progress: logs the records whose children it put
    /// in another order and the own draws it redrew. Readers read the store
    /// after it.
    pub fn finish_update(&mut self) {
        super::child_order::settle(self);
        #[cfg(feature = "window-damage")]
        own_marks::settle(self);
    }

    /// Gives back the room the store's arrays hold past their records and
    /// draws: the room a burst took, such as a first build's or a long
    /// list's. The store's owner calls it at rest, when no frame waits, as
    /// a frame would take the room again. Returns whether most rows stay
    /// free past records made after them, room that only a store cleared
    /// and built anew gives back.
    pub fn trim(&mut self) -> bool {
        super::growth_slack::trim(self)
    }

    // Leaves the own draws of the record at `index` to be compared with what
    // they were at the end of the update. While no reader follows where
    // records redraw, the record's marks wait at once.
    #[expect(
        clippy::inline_always,
        reason = "the collect walk and the update call it for every record; out of line the gauntlet frame took 2% more instructions"
    )]
    #[inline(always)]
    #[cfg(feature = "window-damage")]
    pub(super) fn redraw_pending(&mut self, index: usize) {
        if !self.marks.tracks_redrawn_reach {
            own_marks::lose(self, index);
            return;
        }
        let flags = &mut self.tree[index].flags;
        if !flags.contains(RecordFlags::REDRAW_PENDING) {
            *flags = flags.with(RecordFlags::REDRAW_PENDING);
            self.marks.redrawn.push(RecordRef {
                id: RecordId::from_index(index).expect("a row is a record"),
                generation: self.generations[index],
            });
        }
    }

    // Without window damage a record keeps no marks, and logs each redraw
    // without its reach.
    #[cfg(not(feature = "window-damage"))]
    #[inline]
    pub(super) fn redraw_pending(&mut self, index: usize) {
        self.log(
            RecordEvent::Redrawn(Reach::Unknown),
            RecordId::from_index(index).expect("a row is a record"),
        );
    }

    #[cfg(feature = "window-damage")]
    pub(super) fn reach(&self, index: usize) -> Reach {
        match self.tree[index].states.reach() {
            ReachState::Empty => Reach::Empty,
            ReachState::Finite => Reach::Finite(self.geo[index].reach),
            ReachState::Unknown => Reach::Unknown,
        }
    }

    #[cfg(feature = "window-damage")]
    pub(super) fn set_reach(&mut self, index: usize, reach: Reach) {
        let (state, rect) = match reach {
            Reach::Empty => (ReachState::Empty, Rect::default()),
            Reach::Finite(rect) => (ReachState::Finite, rect),
            Reach::Unknown => (ReachState::Unknown, Rect::default()),
        };
        self.tree[index].states.set_reach(state);
        self.geo[index].reach = rect;
    }

    // Leaves the containment and the reach of the record at `index` and of
    // the ancestors that follow from them to be worked out again. Most often
    // an earlier change in the update left the record so already.
    #[cfg(feature = "window-damage")]
    #[inline]
    pub(super) fn stale(&mut self, index: usize) {
        if !self.tree[index].flags.contains(RecordFlags::REACH_STALE)
            || super::facts::keeps_contained(self, index)
        {
            self.stale_climb(index);
        }
    }

    // Without window damage no reader asks for reach or containment.
    #[cfg(not(feature = "window-damage"))]
    #[inline]
    pub(super) fn stale(&mut self, _index: usize) {}

    #[cfg(feature = "window-damage")]
    #[inline(never)]
    fn stale_climb(&mut self, index: usize) {
        super::facts::forget_contained(self, index);
        self.reach_stale(index);
    }

    // Leaves the reach of the record at `index` and of its ancestors to be
    // worked out again, stopping at the first that waits for it already.
    #[cfg(feature = "window-damage")]
    fn reach_stale(&mut self, index: usize) {
        let mut current = Some(index);
        while let Some(index) = current {
            let flags = &mut self.tree[index].flags;
            if flags.contains(RecordFlags::REACH_STALE) {
                break;
            }
            *flags = flags.with(RecordFlags::REACH_STALE);
            current = self.tree[index].parent.map(RecordId::index);
        }
    }

    /// Works out the reach of every record whose reach a change beneath it
    /// left to be worked out again, as [`LayerRef::reach`] reads it.
    #[cfg(feature = "window-damage")]
    pub fn refresh_reach(&mut self) {
        if let Some(root) = self.root {
            super::reach::refresh(self, root);
        }
    }

    // Leaves the containment of the record at `index` and of its parent,
    // which reads what the record draws, to be worked out again.
    #[inline]
    pub(super) fn stale_with_parent(&mut self, index: usize) {
        self.stale(index);
        if let Some(parent) = self.tree[index].parent {
            self.stale(parent.index());
        }
    }

    /// A store that holds `root` and the tree beneath it as records.
    #[cfg(feature = "layer-tree")]
    pub fn from_layer(root: &LayerNode) -> Self {
        let mut store = Self::new();
        store.describe(root);
        store
    }

    /// Writes `root` and the tree beneath it as records in place of what the
    /// store held, in a new update. Records of the same kind and node at the
    /// same place stay, so the update changes only what differs.
    #[cfg(feature = "layer-tree")]
    pub fn describe(&mut self, root: &LayerNode) {
        self.begin_update();
        super::spec::write_root(self, root);
        self.finish_update();
    }

    /// The record `id` as its readers see it.
    #[inline]
    pub fn layer(&self, id: RecordId) -> LayerRef<'_> {
        LayerRef::new(self, id)
    }

    /// The root record as its readers see it.
    pub fn root_layer(&self) -> Option<LayerRef<'_>> {
        self.root.map(|root| self.layer(root))
    }

    /// Estimated heap memory the store holds, in bytes, for memory reports.
    pub fn heap_bytes(&self) -> usize {
        super::heap_bytes::store_heap_bytes(self)
    }

    /// How many records and draws the store holds: each record counts once,
    /// each primitive of a draw run on its own.
    pub fn node_count(&self) -> usize {
        self.record_count()
            + self.draws.values().count()
            + self.texts.values().count()
            + self.runs.values().map(DrawRunNode::len).sum::<usize>()
            + self.shape_item_count()
    }

    /// How many records the store holds.
    pub fn record_count(&self) -> usize {
        self.tree.len() - self.free_rows.len()
    }

    /// Removes every record.
    pub fn clear(&mut self) {
        self.tree.clear();
        self.geo.clear();
        self.warm.clear();
        self.rare_content_offsets.clear();
        // A record made after the clear takes a generation past every one
        // given out before, so no handle taken before names it. The floor
        // already counts the rows an update cut from the end.
        if let Some(&last) = self.generations.iter().max() {
            self.generation_floor = self.generation_floor.max(last.wrapping_add(1));
        }
        self.generations.clear();
        self.free_rows = Vec::new();
        self.items.clear();
        self.owned_leaves.clear();
        #[cfg(feature = "window-damage")]
        self.marks.clear();
        self.sides.clear();
        self.props.clear();
        self.graphics_layers.clear();
        self.space_layers = 0;
        self.transforms.clear();
        self.draws.clear();
        self.texts.clear();
        self.runs.clear();
        self.clear_shapes();
        self.hashes.clear();
        self.facts.clear();
        self.node_records.clear();
        self.window_followers.clear();
        self.root = None;
        // The store takes an update of its own, which no reader read: a
        // reader of an earlier version finds its changes lost.
        self.update = self.update.next();
        self.journal.clear(self.update);
    }

    // Makes room for `records` records past the rows free to take, so a build
    // that makes them moves no record array to a larger block on the way.
    pub(crate) fn reserve_records(&mut self, records: usize, nodes: usize) {
        let more = records.saturating_sub(self.free_rows.len());
        self.tree.reserve_exact(more);
        self.geo.reserve_exact(more);
        self.warm.reserve_exact(more);
        self.generations.reserve_exact(more);
        self.facts.reserve_rows(self.tree.len() + more);
        self.node_records.reserve(nodes);
        self.items.reserve_items(nodes);
        self.owned_leaves.reserve(nodes.saturating_sub(records));
    }

    /// Makes a record from `seed`, changed in the update in progress, with no
    /// items, at the origin of its parent and of zero size. Its ancestors
    /// take the update as their subtree's; the caller adds it to its
    /// parent's items.
    pub fn insert(&mut self, seed: RecordSeed) -> RecordId {
        let update = self.update;
        #[cfg(feature = "window-damage")]
        let initial_flags = RecordFlags::REACH_STALE;
        #[cfg(not(feature = "window-damage"))]
        let initial_flags = RecordFlags::default();
        let tree = TreeRecord {
            parent: seed.parent,
            items: Span::default(),
            kind: seed.kind,
            states: RowStates::EMPTY,
            flags: initial_flags,
            content_rev: update,
            place_rev: update,
            subtree_rev: update,
            side: None,
        };
        let warm = WarmRecord::new(seed.node);
        let id = match self.free_rows.pop() {
            Some(row) => {
                let index = row as usize;
                self.tree[index] = tree;
                self.geo[index] = GeoRecord::default();
                self.warm[index] = warm;
                self.facts.reopen_row(index);
                RecordId::from_index(index).expect("a freed row was a record")
            }
            None => {
                self.tree.push(tree);
                self.geo.push(GeoRecord::default());
                self.warm.push(warm);
                self.facts.push_row();
                self.generations.push(self.generation_floor);
                RecordId::from_index(self.tree.len() - 1).expect("fewer than 2^32 records")
            }
        };
        self.node_records.claim(id, seed.kind, seed.node);
        match seed.parent {
            Some(parent) => {
                self.note_subtree_change(Some(parent));
                self.stale(parent.index());
            }
            None => self.root = Some(id),
        }
        #[cfg(feature = "window-damage")]
        own_marks::pend_inserted(self, id.index());
        self.log(RecordEvent::Inserted, id);
        if self.journal.follows_stamps() {
            self.journal.stamp(self.record_ref(id));
        }
        id
    }

    // Out of line: inlined into `remove_item`, a removal most updates never
    // make takes room in the code that drops each replaced draw.
    /// Removes `id`, its draws, its properties and every record beneath it.
    #[inline(never)]
    pub fn remove_subtree(&mut self, id: RecordId) {
        self.log(RecordEvent::Removed, id);
        let index = id.index();
        self.node_records
            .release(id, self.tree[index].kind, self.node(id));
        self.release_parent_owned_leaves(id);
        if let Some(parent) = self.tree[index].parent {
            self.stale(parent.index());
        }
        let span = self.tree[index].items;
        for position in 0..span.len() {
            let item = self.items.span(span)[position];
            self.remove_item(item);
        }
        // A free row names no span, so a trim packs the live spans alone.
        self.items.free_span(span);
        self.tree[index].items = Span::default();
        #[cfg(feature = "window-damage")]
        own_marks::release_record(self, id);
        self.hashes.remove(index);
        self.drop_rare_content_offset(index);
        self.drop_props(index);
        if let Some(transform) = self.take_transform_id(index) {
            self.transforms.remove(transform.index());
        }
        self.generations[index] = self.generations[index].wrapping_add(1);
        self.free_rows
            .push(u32::try_from(index).expect("fewer than 2^32 records"));
        if self.root == Some(id) {
            self.root = None;
        }
    }

    /// Removes what `item` holds: a child record's subtree or a draw.
    pub fn remove_item(&mut self, item: Item) {
        match item.kind() {
            ItemKind::Child => {
                if let Some(child) = item.as_child() {
                    self.remove_subtree(child);
                }
            }
            ItemKind::Draw => {
                self.draws.remove(item.index());
            }
            ItemKind::Text => {
                self.texts.remove(item.index());
            }
            ItemKind::Run => {
                if let Some(run) = self.runs.take(item.index()) {
                    self.keep_released(run.command, &run.recording);
                }
            }
            ItemKind::Shape => self.remove_shape_item(item),
        }
    }

    /// A handle to `id` that tells a later holder whether the row went to
    /// another record since.
    #[inline]
    pub fn record_ref(&self, id: RecordId) -> RecordRef {
        RecordRef {
            id,
            generation: self.generations[id.index()],
        }
    }

    /// The record `held` names, while its row still holds that record.
    #[inline]
    pub fn resolve(&self, held: RecordRef) -> Option<RecordId> {
        (self.generations.get(held.id.index()) == Some(&held.generation)).then_some(held.id)
    }

    /// The items of `id` in draw order.
    #[inline]
    pub fn items(&self, id: RecordId) -> &[Item] {
        self.items.span(self.tree[id.index()].items)
    }

    // Writes the items of `id` for the scene builder, which notes the
    // change itself.
    pub(crate) fn write_items(&mut self, id: RecordId, items: &[Item]) {
        self.replace_items(id, items);
        self.stale(id.index());
    }

    // Replaces the items of `id` with `items` and logs the change, leaving
    // its containment and reach to the caller. Returns whether the items
    // differ from the ones it held.
    pub(super) fn replace_items(&mut self, id: RecordId, items: &[Item]) -> bool {
        let index = id.index();
        let old = self.items.span(self.tree[index].items);
        // Draws written in place of removed ones of the same kinds take
        // their handles: the items read as before.
        if old == items {
            return false;
        }
        self.prepare_own_redraw(id);
        let old = self.items.span(self.tree[index].items);
        #[cfg(feature = "window-damage")]
        let forget_children = old.len() != items.len() || !super::facts::same_children(old, items);
        #[cfg(not(feature = "window-damage"))]
        let forget_children = !super::facts::same_children(old, items);
        if forget_children {
            super::facts::forget_children(self, index);
        }
        super::facts::forget_own(self, index);
        let noted = self.journal.follows(RecordEvent::Changed);
        if noted {
            let record = self.record_ref(id);
            self.order.note(record, old, &self.generations);
        }
        self.tree[index].items = self.items.write(self.tree[index].items, items);
        self.touch(index);
        // A reader that follows these changes learns them when the update
        // ends, from the order of the children and the redrawn own draws.
        // Any other write of items is a change of its own.
        if !noted {
            self.journal.note_change(self.update);
        }
        true
    }

    /// Adds a draw primitive for an item.
    pub fn add_draw(&mut self, draw: DrawPrimitiveNode) -> Item {
        Item::new(ItemKind::Draw, self.draws.insert(draw))
    }

    /// Adds a text for an item.
    pub fn add_text(&mut self, text: TextPrimitiveNode) -> Item {
        Item::new(ItemKind::Text, self.texts.insert(text))
    }

    /// Adds a draw run for an item.
    pub fn add_run(&mut self, run: DrawRunNode) -> Item {
        Item::new(ItemKind::Run, self.runs.insert(run))
    }

    /// The draw primitive of a draw item.
    #[inline]
    pub fn draw(&self, item: Item) -> &DrawPrimitiveNode {
        &self.draws[item.index()]
    }

    /// The text of a text item.
    #[inline]
    pub fn text(&self, item: Item) -> &TextPrimitiveNode {
        &self.texts[item.index()]
    }

    #[inline]
    pub(crate) fn text_mut(&mut self, record: RecordId, item: Item) -> &mut TextPrimitiveNode {
        self.prepare_own_redraw(record);
        &mut self.texts[item.index()]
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

    /// The draw run of a run item.
    #[inline]
    pub fn run(&self, item: Item) -> &DrawRunNode {
        &self.runs[item.index()]
    }

    #[inline]
    pub(crate) fn run_mut(&mut self, record: RecordId, item: Item) -> &mut DrawRunNode {
        self.prepare_own_redraw(record);
        &mut self.runs[item.index()]
    }

    pub(crate) fn swap_run_recording(
        &mut self,
        record: RecordId,
        item: Item,
        recording: Rc<CommandRecording>,
    ) {
        // A run handed the recording it draws lets go of nothing.
        if Rc::ptr_eq(&self.runs[item.index()].recording, &recording) {
            return;
        }
        self.prepare_own_redraw(record);
        let run = &mut self.runs[item.index()];
        let command = run.command;
        let old = std::mem::replace(&mut run.recording, recording);
        self.keep_released(command, &old);
    }

    // Keeps `recording`, which `command` recorded and which the store lets
    // go of, for the command's next recording once no reader holds it.
    fn keep_released(&mut self, command: Option<DrawCommandId>, recording: &Rc<CommandRecording>) {
        if let Some(id) = command {
            self.recordings.keep(id, recording);
        }
    }

    /// What `id` draws for.
    #[inline]
    pub fn kind(&self, id: RecordId) -> RecordKind {
        self.tree[id.index()].kind
    }

    /// The layout node `id` draws for.
    #[inline]
    pub fn node(&self, id: RecordId) -> Option<NodeId> {
        self.warm[id.index()].node.map(RecordNode::id)
    }

    /// The record that holds `id`.
    #[inline]
    pub fn parent(&self, id: RecordId) -> Option<RecordId> {
        self.tree[id.index()].parent
    }

    // The record `node` draws through: its layer or its leaf.
    pub(crate) fn record_of(&self, node: NodeId) -> Option<RecordId> {
        self.node_records.get(node)
    }

    /// The flags of `id`.
    #[inline]
    pub fn flags(&self, id: RecordId) -> RecordFlags {
        self.tree[id.index()].flags
    }

    // Writes the flags of `id` for the scene builder, which notes the
    // change itself; `false` when they stay.
    pub(crate) fn write_flags(&mut self, id: RecordId, flags: RecordFlags) -> bool {
        let changed = self.write_flag_row(id.index(), flags);
        if changed {
            self.stale_with_parent(id.index());
        }
        changed
    }

    /// The size of the node rect of `id`.
    #[inline]
    pub fn node_rect(&self, id: RecordId) -> Rect {
        self.geo[id.index()].node_rect()
    }

    // Writes the node rect size of `id` for the scene builder, which notes
    // the change itself; `false` when it stays.
    #[inline]
    pub(crate) fn write_size(&mut self, id: RecordId, width: f32, height: f32) -> bool {
        let index = id.index();
        let size = [width, height];
        if super::records::same_pair(self.geo[index].size, size) {
            return false;
        }
        self.geo[index].size = size;
        self.stale_with_parent(index);
        true
    }

    /// Sets what `id` draws for and the layout node it draws for, and
    /// returns whether either changed. A [`RecordKind::Leaf`] holds no layer
    /// properties and no child layers.
    #[inline]
    pub fn set_kind(&mut self, id: RecordId, kind: RecordKind, node: Option<NodeId>) -> bool {
        let index = id.index();
        let changed =
            self.tree[index].kind != kind || self.warm[index].node != node.map(RecordNode::of);
        if changed {
            self.change_kind(id, kind, node);
        }
        changed
    }

    #[inline(never)]
    fn change_kind(&mut self, id: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let index = id.index();
        self.log(RecordEvent::Released, id);
        self.node_records
            .release(id, self.tree[index].kind, self.node(id));
        self.release_parent_owned_leaves(id);
        self.node_records.claim(id, kind, node);
        self.tree[index].kind = kind;
        self.warm[index].node = node.map(RecordNode::of);
        self.stale_with_parent(index);
        self.log(RecordEvent::Claimed, id);
        self.touch(index);
    }

    // Removes every item of `id` for the scene builder, which notes the
    // change itself.
    pub(crate) fn drop_items(&mut self, id: RecordId) {
        self.release_parent_owned_leaves(id);
        let index = id.index();
        let span = self.tree[index].items;
        if span.len() != 0 {
            self.prepare_own_redraw(id);
        }
        #[cfg(feature = "window-damage")]
        let had_children = span.len() != 0;
        #[cfg(not(feature = "window-damage"))]
        let had_children = !super::facts::same_children(self.items.span(span), &[]);
        if had_children {
            super::facts::forget_children(self, index);
        }
        for position in 0..span.len() {
            let item = self.items.span(span)[position];
            self.remove_item(item);
        }
        self.items.free_span(span);
        self.tree[index].items = Span::default();
        super::facts::forget_own(self, index);
        self.stale(index);
        if span.len() != 0 {
            self.touch(index);
        }
    }

    /// Notes that the update in progress changed what `id` draws: its own
    /// draws, properties or children. Its ancestors take the update as their
    /// subtree's.
    pub fn note_content_change(&mut self, id: RecordId) {
        let index = id.index();
        self.redraw_pending(index);
        self.stale(index);
        super::facts::forget_own(self, index);
        self.touch(index);
        self.note_content_run(index);
        self.raise_content_rev(index);
        self.note_subtree_change(Some(id));
    }

    /// Notes that the update in progress changed the properties of `id`
    /// without changing what it draws: its hashes go, while a raster cache
    /// keyed on its content does not count the update as a content change.
    pub fn note_property_change(&mut self, id: RecordId) {
        let index = id.index();
        if self.tree[index].content_rev != self.update {
            self.log(RecordEvent::Changed, id);
        }
        self.touch(index);
        self.drop_carried_hashes(index);
        self.raise_content_rev(index);
        let update = self.update;
        let tree = &mut self.tree[index];
        // The ancestors of a record that holds the update hold it too.
        if tree.subtree_rev != update {
            tree.subtree_rev = update;
            let parent = tree.parent;
            self.note_subtree_change(parent);
        }
    }

    #[inline]
    fn raise_content_rev(&mut self, index: usize) {
        let tree = &mut self.tree[index];
        #[cfg(feature = "window-damage")]
        if tree.content_rev != self.update {
            tree.flags = tree.flags.with(RecordFlags::MUTATED);
        }
        tree.content_rev = self.update;
    }

    // Notes that the update in progress moved the record at `index`, or its
    // content within it. Its ancestors take the update as their subtree's.
    #[inline]
    pub(super) fn moved(&mut self, index: usize) {
        if self.tree[index].place_rev != self.update {
            self.touch(index);
            #[cfg(feature = "window-damage")]
            {
                self.tree[index].flags = self.tree[index].flags.with(RecordFlags::MUTATED);
            }
            self.tree[index].place_rev = self.update;
            self.log(
                RecordEvent::Moved,
                RecordId::from_index(index).expect("a row is a record"),
            );
            self.note_subtree_change(self.tree[index].parent);
        }
    }

    // Raises the subtree revision of `from` and its ancestors to the update
    // in progress, and leaves their hashes to be worked out again, stopping
    // at the first ancestor that holds the update already.
    #[inline]
    pub(super) fn note_subtree_change(&mut self, from: Option<RecordId>) {
        if let Some(record) = from {
            let tree = &self.tree[record.index()];
            if tree.subtree_rev != self.update || tree.states.hashes_carried() {
                self.raise_subtree_revs(record);
            }
        }
    }

    #[inline(never)]
    fn raise_subtree_revs(&mut self, from: RecordId) {
        let update = self.update;
        let mut current = Some(from);
        while let Some(record) = current {
            let index = record.index();
            if self.tree[index].subtree_rev == update {
                // Every ancestor of a record that holds the update holds it,
                // and an entry is carried only on a record that did not hold
                // it then: no record above this one carries an entry.
                if self.drop_carried_hashes(index) {
                    self.note_content_run(index);
                }
                break;
            }
            let tree = &mut self.tree[index];
            tree.subtree_rev = update;
            current = tree.parent;
            self.note_content_run(index);
        }
    }

    // Counts the update in progress in the content run of the record at
    // `index`, which `LayerRef::content_churns` reads.
    #[cfg(feature = "window-damage")]
    #[inline]
    fn note_content_run(&mut self, index: usize) {
        if let Some(props) = self.props_id(index) {
            self.props[props.index()].content_run.note(self.update);
        }
    }

    // Without window damage no reader asks whether a record's content churns.
    #[cfg(not(feature = "window-damage"))]
    #[inline]
    fn note_content_run(&mut self, _index: usize) {}

    /// The update that last changed what `id` itself draws.
    pub fn content_rev(&self, id: RecordId) -> SceneUpdate {
        self.tree[id.index()].content_rev
    }
}
