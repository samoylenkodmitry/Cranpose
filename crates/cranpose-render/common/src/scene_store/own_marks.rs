// What each own draw of a record draws and where, as an update last left
// them: the next update that redraws the record finds which of them changed.
// Marks populate lazily right before an existing record changes its own draws
// under a redrawn-reach reader. Records that never redraw pay no hashing or
// mark storage on startup.

use std::mem::{size_of, size_of_val};

use cranpose_core::{RecordId, RecordRef, collections::map::HashMap};
use cranpose_ui::{Point, Rect};

use super::{
    ItemRef, LayerRef, Reach, RecordEvent, RecordFlags, RecordKind, SceneStore, Span, SpanPool,
    content_hash, reach,
};

// Sparse per-record damage metadata held only for records that have mutated
// under a redrawn-reach reader or whose unclipped own reach differs from their
// settled subtree reach.
#[derive(Clone, Copy, Default)]
pub(super) struct RecordMarks {
    pub(super) own_marks: Span,
    pub(super) own_reach: Option<Rect>,
}

impl RecordMarks {
    #[inline]
    fn is_empty(&self) -> bool {
        self.own_marks.len() == 0 && self.own_reach.is_none()
    }
}

// One own draw of a record: a hash of what it draws, whether a child lies
// beneath it, and where it draws in the record's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OwnMark {
    print: u64,
    over_children: bool,
    reach: Reach,
}

impl OwnMark {
    // The mark of `item`, drawn at `origin` when it belongs to an owned leaf;
    // `None` for a child.
    #[inline]
    fn of(item: ItemRef<'_>, origin: Option<Point>, over_children: bool) -> Option<Self> {
        let print = content_hash::own_draw_print(item)?;
        let reach = reach::own_draw_reach(item)?;
        let Some(origin) = origin else {
            return Some(Self {
                print,
                over_children,
                reach,
            });
        };
        let origin_mix = u64::from(origin.x.to_bits()).rotate_left(17)
            ^ u64::from(origin.y.to_bits()).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Some(Self {
            print: print ^ origin_mix,
            over_children,
            reach: reach.mapped(|rect| rect.translate(origin.x, origin.y)),
        })
    }
}

// An owned leaf of `parent` that the update in progress may have changed.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TouchedLeaf {
    parent: RecordId,
    slot: u32,
}

// The store's part that keeps the marks.
#[derive(Clone, Default)]
pub(crate) struct Marks {
    pub(super) pool: SpanPool<OwnMark>,
    // The records whose own draws the update in progress may have changed,
    // which its end compares with what they drew before.
    pub(super) redrawn: Vec<RecordRef>,
    // The owned leaves that the update in progress may have changed one by
    // one, which its end marks anew without their parents' other draws.
    touched: Vec<TouchedLeaf>,
    // The marks of the own draws of the record whose end of update is
    // being worked out.
    scratch: Vec<OwnMark>,
    // Separate changed reaches collected for one redrawn record; reused across
    // records and updates so steady partial frames allocate nothing.
    changed_scratch: Vec<Reach>,
    // Sparse per-record own-draw marks and side own-reach rects.
    pub(super) entries: HashMap<RecordId, RecordMarks>,
    // Cached `journal.wants_redrawn_reach(update)` for the hot baseline check.
    pub(super) tracks_redrawn_reach: bool,
}

impl Marks {
    pub(super) fn tracking(tracks_redrawn_reach: bool) -> Self {
        Self {
            tracks_redrawn_reach,
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn own_marks_span(&self, id: RecordId) -> Span {
        self.entries
            .get(&id)
            .map_or_default(|entry| entry.own_marks)
    }

    #[inline]
    pub(super) fn own_reach_rect(&self, id: RecordId) -> Option<Rect> {
        self.entries.get(&id).and_then(|entry| entry.own_reach)
    }

    pub(super) fn set_own_reach_rect(&mut self, id: RecordId, rect: Rect) {
        self.entries.entry(id).or_default().own_reach = Some(rect);
    }

    pub(super) fn clear_own_reach_rect(&mut self, id: RecordId) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.own_reach = None;
            if entry.is_empty() {
                self.entries.remove(&id);
            }
        }
    }

    fn set_own_marks_span(&mut self, id: RecordId, span: Span) {
        if span.len() == 0 {
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.own_marks = Span::default();
                if entry.is_empty() {
                    self.entries.remove(&id);
                }
            }
        } else {
            self.entries.entry(id).or_default().own_marks = span;
        }
    }

    fn take_own_marks_span(&mut self, id: RecordId) -> Span {
        let Some(entry) = self.entries.get_mut(&id) else {
            return Span::default();
        };
        let span = std::mem::take(&mut entry.own_marks);
        if entry.is_empty() {
            self.entries.remove(&id);
        }
        span
    }

    pub(super) fn clear(&mut self) {
        self.pool.clear();
        self.redrawn.clear();
        self.touched.clear();
        self.changed_scratch.clear();
        self.entries.clear();
        self.tracks_redrawn_reach = false;
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.pool.heap_bytes()
            + size_of_val(self.scratch.as_slice())
            + size_of_val(self.changed_scratch.as_slice())
            + self.touched.capacity() * size_of::<TouchedLeaf>()
            + self.entries.capacity() * (size_of::<(RecordId, RecordMarks)>() + 1)
    }
}

// Snapshots `id`'s current own draws before the first edit in an update when a
// reader follows redrawn reach. Drops stale marks when no reader follows it.
#[inline]
pub(super) fn ensure_baseline(store: &mut SceneStore, id: RecordId) {
    let record = &mut store.tree[id.index()];
    record.states.invalidate_own();
    if record.flags.contains(RecordFlags::OWN_MARKS_HELD) != store.marks.tracks_redrawn_reach {
        sync_baseline(store, id);
    }
}

// Snapshots the own draws of `parent` as [`ensure_baseline`] does, before an
// edit of its owned leaf `slot` alone.
#[inline]
pub(super) fn ensure_leaf_baseline(store: &mut SceneStore, parent: RecordId, slot: usize) {
    if store.marks.tracks_redrawn_reach {
        touch_leaf(store, parent, slot);
    } else {
        ensure_baseline(store, parent);
    }
}

#[inline(never)]
fn touch_leaf(store: &mut SceneStore, parent: RecordId, slot: usize) {
    let leaf = TouchedLeaf {
        parent,
        slot: u32::try_from(slot).expect("fewer than 2^32 owned leaves in one parent"),
    };
    // One change of a leaf often writes it twice.
    if store.marks.touched.last() == Some(&leaf) {
        return;
    }
    let index = parent.index();
    let record = &mut store.tree[index];
    record.states.invalidate_own_reach();
    if !record.flags.contains(RecordFlags::OWN_MARKS_HELD) {
        sync_baseline(store, parent);
    }
    store.marks.touched.push(leaf);
    store.redraw_pending(index);
}

#[cold]
#[inline(never)]
fn sync_baseline(store: &mut SceneStore, id: RecordId) {
    let index = id.index();
    let flags = store.tree[index].flags;
    if store.marks.tracks_redrawn_reach {
        if !flags.contains(RecordFlags::INSERTED) {
            record_baseline(store, id);
        }
    } else if flags.contains(RecordFlags::OWN_MARKS_HELD) {
        drop_marks(store, id);
    }
}

pub(super) fn release_record(store: &mut SceneStore, id: RecordId) {
    let index = id.index();
    let has_marks = store.tree[index]
        .flags
        .contains(RecordFlags::OWN_MARKS_HELD);
    let has_side = store.tree[index].states.own_reach() == super::OwnReachState::SideRect;
    if (has_marks || has_side)
        && let Some(entry) = store.marks.entries.remove(&id)
    {
        store.marks.pool.free_span(entry.own_marks);
    }
}

#[cold]
#[inline(never)]
fn record_baseline(store: &mut SceneStore, id: RecordId) {
    remark(store, id, |_, _| ());
    let flags = &mut store.tree[id.index()].flags;
    *flags = flags.with(RecordFlags::OWN_MARKS_HELD);
}

#[cold]
#[inline(never)]
fn drop_marks(store: &mut SceneStore, id: RecordId) {
    let flags = &mut store.tree[id.index()].flags;
    *flags = flags.without(RecordFlags::OWN_MARKS_HELD);
    let span = store.marks.take_own_marks_span(id);
    store.marks.pool.free_span(span);
}

// Lets go, at rest, of what the next work on a record finds out anew: every
// record's marks, which an update takes before it edits the record, and the
// own reach of a record whose reach is stale, which the refresh reads from its
// items. An update at work keeps its own.
pub(super) fn trim(store: &mut SceneStore) {
    let (marks, tree) = (&mut store.marks, &mut store.tree);
    if !marks.redrawn.is_empty() {
        return;
    }
    marks.entries.retain(|id, entry| {
        let row = &mut tree[id.index()];
        row.flags = row.flags.without(RecordFlags::OWN_MARKS_HELD);
        entry.own_marks = Span::default();
        if row.flags.contains(RecordFlags::REACH_STALE) {
            row.states.invalidate_own();
            return false;
        }
        !entry.is_empty()
    });
    marks.pool = SpanPool::default();
    marks.entries.shrink_to_fit();
}

// Logs where the own draws of each record the update may have redrawn
// changed, and keeps their marks for the next update.
pub(super) fn settle(store: &mut SceneStore) {
    if !store.marks.redrawn.is_empty() {
        settle_redrawn(store, store.marks.tracks_redrawn_reach);
    }
}

// Out of line: only a reader that follows where records redraw leaves
// records to settle.
#[inline(never)]
fn settle_redrawn(store: &mut SceneStore, follow: bool) {
    let mut redrawn = std::mem::take(&mut store.marks.redrawn);
    let mut changed = std::mem::take(&mut store.marks.changed_scratch);
    let mut touched = std::mem::take(&mut store.marks.touched);
    touched.sort_unstable();
    touched.dedup();
    for record in redrawn.drain(..) {
        let Some(id) = store.resolve(record) else {
            continue;
        };
        let index = id.index();
        let any_own = store.tree[index].states.take_own_redrawn();
        let flags = store.tree[index].flags;
        if !flags.contains(RecordFlags::REDRAW_PENDING) {
            continue;
        }
        // A reader that stopped following where records redraw since the
        // record waited for this end of the update.
        if !follow {
            lose(store, index);
            continue;
        }
        store.tree[index].flags = flags.without(RecordFlags::REDRAW_STATE);
        // A record made in this update is new as a whole; its baseline marks
        // stay unmaterialized until a later update mutates it.
        if flags.contains(RecordFlags::INSERTED) {
            continue;
        }
        // Without a captured baseline, no own item of this record was mutated
        // in the update.
        if !flags.contains(RecordFlags::OWN_MARKS_HELD) {
            continue;
        }
        changed.clear();
        if any_own {
            remark(store, id, |old, new| {
                collect_changed(old, new, &mut changed);
            });
        } else {
            remark_leaves(store, id, leaves_of(&touched, id), &mut changed);
        }
        if !changed.is_empty() {
            let clip = LayerRef::new(store, id).visual_clip_rect();
            let reach_before =
                (store.tree[index].kind == RecordKind::Leaf).then(|| store.reach(index));
            let mut all_within = reach_before.is_some();
            for part in changed.drain(..) {
                let part = part.within(clip);
                if part == Reach::Empty {
                    continue;
                }
                if let Some(before) = reach_before {
                    all_within &= reach::holds(before, part);
                }
                store.log(RecordEvent::Redrawn(part), id);
            }
            // The store holds the reach of the refresh before the update
            // still, the one a reader's areas follow.
            if all_within {
                let flags = &mut store.tree[index].flags;
                *flags = flags.with(RecordFlags::REDRAWN_WITHIN);
            }
        }
    }
    touched.clear();
    store.marks.touched = touched;
    store.marks.changed_scratch = changed;
    store.marks.redrawn = redrawn;
}

// Marks the newly inserted record at `index` so mutations within the same
// update do not snapshot a baseline or log a redraw alongside `Inserted`.
#[inline]
pub(super) fn pend_inserted(store: &mut SceneStore, index: usize) {
    if !store.marks.tracks_redrawn_reach {
        return;
    }
    let flags = &mut store.tree[index].flags;
    *flags = flags.with(RecordFlags::INSERTED);
    store.redraw_pending(index);
}

// Loses the marks for the redraw of the record at `index` while no reader
// follows where records redraw, and logs the redraw without its reach. A
// record the update made logs none.
#[inline]
pub(super) fn lose(store: &mut SceneStore, index: usize) {
    let flags = store.tree[index].flags;
    store.tree[index].flags = flags.without(RecordFlags::REDRAW_STATE);
    let id = RecordId::from_index(index).expect("a row is a record");
    if flags.contains(RecordFlags::OWN_MARKS_HELD) {
        drop_marks(store, id);
    }
    if !flags.contains(RecordFlags::INSERTED) {
        store.log(RecordEvent::Redrawn(Reach::Unknown), id);
    }
}

// Works out the marks of the own draws of `id` anew; returns what `read`
// reads of the marks before and the new ones.
fn remark<R>(
    store: &mut SceneStore,
    id: RecordId,
    read: impl FnOnce(&[OwnMark], &[OwnMark]) -> R,
) -> R {
    let mut marks = std::mem::take(&mut store.marks.scratch);
    marks.clear();
    let mut over_children = false;
    let layer = LayerRef::new(store, id);
    let content_offset = layer.content_offset();
    let owned = layer.owned_leaves();
    let mut leaf_cursor = 0usize;
    for (pos, item) in layer.items().enumerate() {
        while leaf_cursor < owned.len() && owned[leaf_cursor].item_range().end <= pos {
            leaf_cursor += 1;
        }
        let owned_origin = owned
            .get(leaf_cursor)
            .filter(|leaf| leaf.item_range().contains(&pos))
            .map(|leaf| {
                let origin = leaf.origin();
                Point::new(origin.x + content_offset.x, origin.y + content_offset.y)
            });
        match OwnMark::of(item, owned_origin, over_children) {
            Some(mark) => marks.push(mark),
            None => over_children = true,
        }
    }
    let span = store.marks.own_marks_span(id);
    let existing = store.marks.pool.span(span);
    let unchanged = existing == marks.as_slice();
    let read = read(existing, &marks);
    if !unchanged {
        let written = store.marks.pool.write(span, &marks);
        store.marks.set_own_marks_span(id, written);
    }
    store.marks.scratch = marks;
    read
}

// The touched leaves of `parent` among `touched`, in order.
fn leaves_of(touched: &[TouchedLeaf], parent: RecordId) -> &[TouchedLeaf] {
    let from = touched.partition_point(|leaf| leaf.parent < parent);
    let own = &touched[from..];
    &own[..own.partition_point(|leaf| leaf.parent == parent)]
}

// Marks the draws of the `touched` owned leaves of `id` anew, and collects
// where they changed. Its other draws keep their marks.
fn remark_leaves(
    store: &mut SceneStore,
    id: RecordId,
    touched: &[TouchedLeaf],
    changed: &mut Vec<Reach>,
) {
    let marks = store.marks.own_marks_span(id);
    let mut children = 0;
    let mut counted = 0;
    for leaf in touched {
        let layer = LayerRef::new(store, id);
        let leaf = layer.owned_leaves()[leaf.slot as usize];
        let (origin, offset) = (leaf.origin(), layer.content_offset());
        let origin = Point::new(origin.x + offset.x, origin.y + offset.y);
        let range = leaf.item_range();
        // A child among the items has no mark.
        children += store.items(id)[counted..range.start]
            .iter()
            .filter(|item| item.as_child().is_some())
            .count();
        counted = range.start;
        for at in range {
            let layer = LayerRef::new(store, id);
            let item = layer.resolve_item(store.items(id)[at]);
            let new = OwnMark::of(item, Some(origin), children > 0)
                .expect("an owned leaf holds own draws alone");
            let mark = &mut store.marks.pool.span_mut(marks)[at - children];
            if !marks_alike(mark, &new) {
                push_pair_change(changed, mark.reach, new.reach);
                *mark = new;
            }
        }
    }
}

const MAX_SEPARATE_CHANGES: usize = 128;

#[inline]
fn marks_alike(old: &OwnMark, new: &OwnMark) -> bool {
    (old.print, old.over_children) == (new.print, new.over_children)
}

#[inline]
fn rects_touch_or_overlap(a: Rect, b: Rect) -> bool {
    a.x <= b.x + b.width && b.x <= a.x + a.width && a.y <= b.y + b.height && b.y <= a.y + a.height
}

fn push_change(out: &mut Vec<Reach>, part: Reach) {
    if part == Reach::Empty {
        return;
    }
    if part == Reach::Unknown {
        out.clear();
        out.push(Reach::Unknown);
        return;
    }
    if matches!(out.first(), Some(Reach::Unknown)) {
        return;
    }
    if out.len() >= MAX_SEPARATE_CHANGES {
        let merged = out.drain(..).fold(part, Reach::union);
        out.push(merged);
        return;
    }
    out.push(part);
}

fn push_pair_change(out: &mut Vec<Reach>, old: Reach, new: Reach) {
    match (old, new) {
        (Reach::Empty, other) | (other, Reach::Empty) => push_change(out, other),
        (Reach::Unknown, _) | (_, Reach::Unknown) => push_change(out, Reach::Unknown),
        (Reach::Finite(a), Reach::Finite(b)) if rects_touch_or_overlap(a, b) => {
            push_change(out, Reach::Finite(a.union(b)));
        }
        (Reach::Finite(a), Reach::Finite(b)) => {
            push_change(out, Reach::Finite(a));
            push_change(out, Reach::Finite(b));
        }
    }
}

// Collects the separate areas where `old` and `new` differ, skipping unchanged
// marks in between so distant edited leaves stay separate damage rects.
fn collect_changed(old: &[OwnMark], new: &[OwnMark], out: &mut Vec<Reach>) {
    let start = old
        .iter()
        .zip(new)
        .take_while(|&(o, n)| marks_alike(o, n))
        .count();
    let (old, new) = (&old[start..], &new[start..]);
    if old.is_empty() && new.is_empty() {
        return;
    }
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|&(o, n)| marks_alike(o, n))
        .count();
    let old = &old[..old.len() - end];
    let new = &new[..new.len() - end];
    if old.len() == new.len() {
        for (o, n) in old.iter().zip(new) {
            if !marks_alike(o, n) {
                push_pair_change(out, o.reach, n.reach);
            }
        }
        return;
    }
    let common = old.len().min(new.len());
    let front_matches = old[..common]
        .iter()
        .zip(&new[..common])
        .filter(|&(o, n)| marks_alike(o, n))
        .count();
    let back_matches = old[old.len() - common..]
        .iter()
        .zip(&new[new.len() - common..])
        .filter(|&(o, n)| marks_alike(o, n))
        .count();
    if front_matches >= back_matches {
        for (o, n) in old[..common].iter().zip(&new[..common]) {
            if !marks_alike(o, n) {
                push_pair_change(out, o.reach, n.reach);
            }
        }
        for mark in &old[common..] {
            push_change(out, mark.reach);
        }
        for mark in &new[common..] {
            push_change(out, mark.reach);
        }
    } else {
        for mark in &old[..old.len() - common] {
            push_change(out, mark.reach);
        }
        for mark in &new[..new.len() - common] {
            push_change(out, mark.reach);
        }
        for (o, n) in old[old.len() - common..]
            .iter()
            .zip(&new[new.len() - common..])
        {
            if !marks_alike(o, n) {
                push_pair_change(out, o.reach, n.reach);
            }
        }
    }
}

// Where the draws of `marks` reach.
pub(super) fn reach(marks: &[OwnMark]) -> Reach {
    marks
        .iter()
        .fold(Reach::Empty, |reach, mark| reach.union(mark.reach))
}
