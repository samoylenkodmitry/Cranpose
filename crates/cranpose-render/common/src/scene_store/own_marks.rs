// What each own draw of a record draws and where, as an update last left
// them: the next update that redraws the record finds which of them changed.
// Marks populate lazily right before an existing record changes its own draws
// under a redrawn-reach reader. Records that never redraw pay no hashing or
// mark storage on startup.

use std::mem::{size_of, size_of_val};

use cranpose_core::{RecordId, RecordRef, collections::map::HashMap};
use cranpose_ui::Rect;

use super::{
    LayerRef, Reach, RecordEvent, RecordFlags, RecordKind, SceneStore, SpanPool, content_hash,
    reach,
};

// One own draw of a record: a hash of what it draws, whether a child lies
// beneath it, and where it draws in the record's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OwnMark {
    print: u64,
    over_children: bool,
    reach: Reach,
}

// The store's part that keeps the marks.
#[derive(Clone, Default)]
pub(crate) struct Marks {
    pub(super) pool: SpanPool<OwnMark>,
    // The records whose own draws the update in progress may have changed,
    // which its end compares with what they drew before.
    pub(super) redrawn: Vec<RecordRef>,
    // The marks of the own draws of the record whose end of update is
    // being worked out.
    scratch: Vec<OwnMark>,
    // Unclipped finite own-draw rects for records whose own draws differ from
    // their settled subtree reach.
    pub(super) own_reach_rects: HashMap<RecordId, Rect>,
    // Cached `journal.wants_redrawn_reach(update)` for the hot baseline check.
    pub(super) tracks_redrawn_reach: bool,
}

impl Marks {
    pub(super) fn clear(&mut self) {
        self.pool.clear();
        self.redrawn.clear();
        self.own_reach_rects.clear();
        self.tracks_redrawn_reach = false;
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.pool.heap_bytes()
            + size_of_val(self.scratch.as_slice())
            + self.own_reach_rects.capacity() * size_of::<(RecordId, Rect)>()
    }
}

// Snapshots `id`'s current own draws before the first edit in an update when a
// reader follows redrawn reach. Drops stale marks when no reader follows it.
#[inline]
pub(super) fn ensure_baseline(store: &mut SceneStore, id: RecordId) {
    let index = id.index();
    let tree = &mut store.tree[index];
    tree.reach_state.invalidate_own();
    if tree.flags.contains(RecordFlags::OWN_MARKS_HELD) != store.marks.tracks_redrawn_reach {
        sync_baseline(store, id);
    }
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
        drop_marks(store, index);
    }
}

pub(super) fn release_record(store: &mut SceneStore, id: RecordId) {
    let index = id.index();
    store
        .marks
        .pool
        .free_span(std::mem::take(&mut store.warm[index].own_marks));
    if store.tree[index].reach_state.own_reach() == super::OwnReachState::SideRect {
        store.marks.own_reach_rects.remove(&id);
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
fn drop_marks(store: &mut SceneStore, index: usize) {
    let flags = &mut store.tree[index].flags;
    *flags = flags.without(RecordFlags::OWN_MARKS_HELD);
    store
        .marks
        .pool
        .free_span(std::mem::take(&mut store.warm[index].own_marks));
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
    for record in redrawn.drain(..) {
        let Some(id) = store.resolve(record) else {
            continue;
        };
        let index = id.index();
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
        let changed = remark(store, id, changed);
        if changed != Reach::Empty {
            let clip = LayerRef::new(store, id).visual_clip_rect();
            let changed = changed.within(clip);
            // The store holds the reach of the refresh before the update
            // still, the one a reader's areas follow.
            if store.tree[index].kind == RecordKind::Leaf
                && reach::holds(store.reach(index), changed)
            {
                let flags = &mut store.tree[index].flags;
                *flags = flags.with(RecordFlags::REDRAWN_WITHIN);
            }
            store.log(RecordEvent::Redrawn(changed), id);
        }
    }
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
    if flags.contains(RecordFlags::OWN_MARKS_HELD) {
        drop_marks(store, index);
    }
    if !flags.contains(RecordFlags::INSERTED) {
        store.log(
            RecordEvent::Redrawn(Reach::Unknown),
            RecordId::from_index(index).expect("a row is a record"),
        );
    }
}

// Works out the marks of the own draws of `id` anew; returns what `read`
// reads of the marks before and the new ones.
fn remark<R>(
    store: &mut SceneStore,
    id: RecordId,
    read: impl FnOnce(&[OwnMark], &[OwnMark]) -> R,
) -> R {
    let index = id.index();
    let mut marks = std::mem::take(&mut store.marks.scratch);
    marks.clear();
    let mut over_children = false;
    for item in LayerRef::new(store, id).items() {
        match (
            content_hash::own_draw_print(item),
            reach::own_draw_reach(item),
        ) {
            (Some(print), Some(reach)) => marks.push(OwnMark {
                print,
                over_children,
                reach,
            }),
            _ => over_children = true,
        }
    }
    let span = store.warm[index].own_marks;
    let existing = store.marks.pool.span(span);
    let unchanged = existing == marks.as_slice();
    let read = read(existing, &marks);
    if !unchanged {
        store.warm[index].own_marks = store.marks.pool.write(span, &marks);
    }
    store.marks.scratch = marks;
    read
}

// Where the draws of `old` and `new` differ: those past the run they start
// with alike and before the run they end with alike.
fn changed(old: &[OwnMark], new: &[OwnMark]) -> Reach {
    let alike = |(old, new): (&OwnMark, &OwnMark)| {
        (old.print, old.over_children) == (new.print, new.over_children)
    };
    let start = old.iter().zip(new).take_while(|&pair| alike(pair)).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|&pair| alike(pair))
        .count();
    reach(&old[..old.len() - end]).union(reach(&new[..new.len() - end]))
}

// Where the draws of `marks` reach.
pub(super) fn reach(marks: &[OwnMark]) -> Reach {
    marks
        .iter()
        .fold(Reach::Empty, |reach, mark| reach.union(mark.reach))
}
