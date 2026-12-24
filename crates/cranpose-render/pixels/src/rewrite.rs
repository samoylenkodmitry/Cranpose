//! The changed subtrees of an update, pushed again in one session over their
//! old items, records and passed-down entries in the scene that holds them.
//! While the new items match the old ones in kind and draw order, each takes
//! the old item's place, and the pair adds the area where the two draw
//! differently. From the first one that does not match, the subtree pushes
//! into a spill scene, whose items take the place of the old ones left when
//! the subtree ends, and what follows moves. A frame mostly pushes a changed
//! subtree as it pushed it before, so the spill seldom holds anything.

use std::ops::Range;

use cranpose_render_common::scene_store::RecordChanges;

use crate::{
    damage::{self, ItemReach, PairChange, add_changed_pair, add_changed_runs},
    draw::{ClipBounds, RenderItem},
    pipeline::UpdatedReach,
    scene::{Inherited, ItemCounts, PassedDown, RasterScene, SubtreeItems},
    scene_item::SceneItem,
    shift::Shift,
};

// Where a pushed item lands during a subtree rewrite.
pub(crate) enum Placement {
    Unchanged,
    Replaced(usize),
    Spill,
}

// Where in a scene's lists a subtree's next item, record and passed-down
// entry go.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Places {
    items: ItemCounts,
    records: usize,
    passed_down: usize,
}

// Where the passed-down entries of the records before a place in the scene
// end. The subtrees of an update come in the order of their records, so each
// scan goes on from where the one before it stopped.
#[derive(Default)]
struct EntriesBefore {
    // The records before this place are scanned.
    records: usize,
    // One past the largest entry those records hold, zero for none.
    end: usize,
}

impl EntriesBefore {
    fn of(&mut self, subtrees: &[SubtreeItems], record: usize) -> usize {
        if record < self.records {
            *self = Self::default();
        }
        for entry in subtrees[self.records..record]
            .iter()
            .filter_map(|before| before.passed_down)
        {
            self.end = self.end.max(entry + 1);
        }
        self.records = record;
        self.end
    }
}

// Where the old item at `at` of the draw order reached, as `reach` holds it
// when `held` says so.
fn reach_at(reach: &mut [Option<ClipBounds>], held: UpdatedReach, at: usize) -> ItemReach<'_> {
    match reach.get_mut(at) {
        Some(slot) if held == UpdatedReach::Held => ItemReach::Replaced(slot),
        _ => ItemReach::Unknown,
    }
}

// What becomes of a subtree that a rewrite meets beneath its root.
pub(crate) enum Met {
    // Nothing changed in the subtree or its place: its old items, records and
    // entries stay, and the rewrite goes on past them.
    Kept,
    // The subtree pushes again, its record having passed down the entry named
    // when it pushed before.
    Pushes(Option<usize>),
}

#[derive(Default)]
pub(crate) struct Rewrite {
    // The subtree being pushed: where its next item, record and entry go.
    next: Places,
    // Where the old subtree's items, records and entries end.
    stop: Places,
    // Where the subtree's pushes went on in `spill` from, once one did not
    // match the old item in its place.
    spilled_at: Option<Places>,
    // Empty between two subtrees: the splice that ends a subtree drains it.
    spill: RasterScene,
    // How many of the owned leaves that push alone took the place of their
    // old items.
    leaves: usize,
    // Whether a record the subtree placed is another than the old one in
    // its place, or lies in the spill: the scene's routes to the subtree's
    // records no longer hold.
    rerouted: bool,
    // The fields from here on belong to the update, from `begin_update` to
    // `end_update`. The part of the frame whose changed pixels `areas` takes.
    window: ClipBounds,
    // Whether `reach` holds where each item of the scene reaches.
    held: UpdatedReach,
    reach: Vec<Option<ClipBounds>>,
    areas: Vec<ClipBounds>,
    // Whether a splice changed how many records or entries the scene holds:
    // the places found for the subtrees after it no longer hold.
    shifted: bool,
    entries: EntriesBefore,
}

impl Rewrite {
    // Starts the update's session, whose changed pixels in `window` it will
    // add to its areas, taking `reach`, which holds where each item reaches
    // when `held` says so.
    pub(crate) fn begin_update(
        &mut self,
        window: ClipBounds,
        reach: &mut Vec<Option<ClipBounds>>,
        held: UpdatedReach,
    ) {
        self.window = window;
        (self.reach, self.held) = (std::mem::take(reach), held);
        self.shifted = false;
        self.entries = EntriesBefore::default();
    }

    // Ends the update's session: hands back the reach list it took, adds the
    // areas it changed, in the order it changed them, to `areas`, and says
    // whether the reach list still holds where each item of the scene
    // reaches.
    pub(crate) fn end_update(
        &mut self,
        reach: &mut Vec<Option<ClipBounds>>,
        areas: &mut Vec<ClipBounds>,
    ) -> UpdatedReach {
        *reach = std::mem::take(&mut self.reach);
        areas.append(&mut self.areas);
        self.held
    }

    // Whether the places found for the subtrees of the update before a
    // splice no longer hold.
    pub(crate) fn shifted(&self) -> bool {
        self.shifted
    }

    // Starts the rewrite of the subtree whose record in `scene` is `record`.
    // `false` when the subtree's passed-down entries do not lie in one run.
    pub(crate) fn start(&mut self, scene: &RasterScene, record: usize) -> bool {
        let Some((extent, first)) = scene.subtree_span(record) else {
            return false;
        };
        let head = &scene.subtrees[record];
        // A subtree with no entries of its own takes its new ones after the
        // entries of the records before it, which the walk pushed first.
        let first = if extent.passed_down == 0 {
            self.entries.of(&scene.subtrees, record)
        } else {
            first
        };
        self.next = Places {
            items: head.start,
            records: record,
            passed_down: first,
        };
        self.stop = Places {
            items: head.stop,
            records: record + extent.records,
            passed_down: first + extent.passed_down,
        };
        self.spilled_at = None;
        self.rerouted = false;
        true
    }

    // Starts the rewrite of owned leaves alone, each of which `start_leaf`
    // puts over its old items.
    pub(crate) fn start_leaves(&mut self) {
        self.leaves = 0;
        self.spilled_at = None;
    }

    // The owned leaf that pushes next takes the place of the items at
    // `items` of the draw order `order`.
    pub(crate) fn start_leaf(&mut self, order: &[RenderItem], items: Range<usize>) {
        let mut first = ItemCounts {
            order: items.start,
            ..ItemCounts::default()
        };
        // The items of a kind follow each other in its list.
        for &item in order[items.clone()].iter().rev() {
            match item {
                RenderItem::Shape(index) => first.shapes = index,
                RenderItem::Image(index) => first.images = index,
                RenderItem::Text(index) => first.texts = index,
                RenderItem::Shadow(index) => first.shadows = index,
                RenderItem::BackdropBlur(index) => first.backdrop_blurs = index,
            }
        }
        self.next.items = first;
        self.stop.items = ItemCounts {
            order: items.end,
            ..first
        };
    }

    // The leaf pushed all its items.
    pub(crate) fn end_leaf(&mut self) {
        let filled = self.next.items.order == self.stop.items.order;
        self.leaves += usize::from(filled && self.spilled_at.is_none());
    }

    // Ends the rewrite of owned leaves alone and says how many took the
    // place of their old items. An item that no old one had a place for goes.
    pub(crate) fn end_leaves(&mut self) -> usize {
        if self.spilled_at.is_some() {
            self.spill.clear();
        }
        self.leaves
    }

    // Moves the items `items` of `scene`'s draw order by `shift`, adding the
    // areas where they draw differently.
    pub(crate) fn move_items(
        &mut self,
        scene: &mut RasterScene,
        items: Range<usize>,
        shift: Shift,
    ) {
        for at in items {
            let item = scene.order[at];
            let reach = reach_at(&mut self.reach, self.held, at);
            damage::move_item(scene, item, shift, reach, self.window, &mut self.areas);
        }
    }

    // How many items of each kind the scene would hold up to where the
    // subtree pushes next, were the spill in place.
    pub(crate) fn counts(&self) -> ItemCounts {
        match self.spilled_at {
            Some(at) => self.spill.counts().moved(ItemCounts::default(), at.items),
            None => self.next.items,
        }
    }

    // How many records the scene would hold up to where the subtree opens
    // its next one, were the spill in place.
    pub(crate) fn record_count(&self) -> usize {
        match self.spilled_at {
            Some(at) => at.records + self.spill.subtrees.len(),
            None => self.next.records,
        }
    }

    // The place in `scene`'s list of `item`'s kind that `item` takes: the old
    // item's where the subtree pushes next, when that one is of its kind,
    // with the areas the two draw differently added. `Placement::Unchanged`
    // keeps the old slot untouched; `Placement::Spill` sends the item and
    // every one after it to the spill.
    pub(crate) fn place<T: SceneItem>(&mut self, scene: &mut RasterScene, item: &T) -> Placement {
        if self.spilled_at.is_none() {
            let at = self.next.items.order;
            let slot = *T::count(&mut self.next.items);
            let (list, order) = T::lists(scene);
            if at < self.stop.items.order && T::index_of(order[at]) == Some(slot) {
                let reach = reach_at(&mut self.reach, self.held, at);
                let change = add_changed_pair(
                    list[slot].as_ref(),
                    item.as_ref(),
                    reach,
                    &self.window,
                    &mut self.areas,
                );
                self.next.items.order += 1;
                *T::count(&mut self.next.items) += 1;
                return match change {
                    PairChange::Same => Placement::Unchanged,
                    PairChange::Different => Placement::Replaced(slot),
                };
            }
            self.start_spill();
        }
        Placement::Spill
    }

    // The subtree's pushes go on in the spill from where it pushes next. A
    // spill seldom starts, so its start stays out of line of each item's
    // push, whose code the ESP32 holds in IRAM.
    #[cold]
    #[inline(never)]
    fn start_spill(&mut self) {
        self.spilled_at = Some(self.next);
    }

    // Pushes `item` into the spill, where `place` sent it. A spill seldom
    // runs, so it stays out of line of each item's push, whose code the ESP32
    // holds in IRAM.
    #[cold]
    #[inline(never)]
    pub(crate) fn spill<T: SceneItem>(&mut self, item: T) {
        self.spill.append_item(item);
    }

    // Whether the subtree notes its next passed-down entry over the old one
    // at `entry`, which holds what was passed down before.
    pub(crate) fn notes_over(&self, entry: usize) -> bool {
        self.spilled_at.is_none() && self.next.passed_down == entry
    }

    // Meets the record of `changes`, which takes `inherited` from above, where
    // the subtree opens its next one.
    pub(crate) fn meet(
        &mut self,
        records: &[SubtreeItems],
        changes: RecordChanges,
        inherited: Inherited,
    ) -> Met {
        if self.spilled_at.is_some() || self.next.records >= self.stop.records {
            return Met::Pushes(None);
        }
        let old = &records[self.next.records];
        if old.changes.record() != changes.record() {
            return Met::Pushes(None);
        }
        if inherited == Inherited::Same
            && old.changes.same_subtree(changes)
            && old.changes.same_place(changes)
            && old.start == self.next.items
            && self.pass_entries(&records[self.next.records..old.end])
        {
            self.next.items = old.stop;
            self.next.records = old.end;
            return Met::Kept;
        }
        Met::Pushes(old.passed_down)
    }

    // Goes past the entries that the records `kept` passed down. `false`
    // when they do not lie where the subtree notes its next one.
    fn pass_entries(&mut self, kept: &[SubtreeItems]) -> bool {
        let entry = |record: &SubtreeItems| record.passed_down;
        let Some(first) = kept.iter().find_map(entry) else {
            return true;
        };
        if first != self.next.passed_down {
            return false;
        }
        self.next.passed_down = kept.iter().rev().find_map(entry).unwrap_or(first) + 1;
        true
    }

    // Puts `record` in place of the old record where the subtree opens its
    // next one, while the old subtree has one there; else into the spill.
    // Returns where the record would lie, were the spill in place.
    pub(crate) fn place_record(
        &mut self,
        records: &mut [SubtreeItems],
        record: SubtreeItems,
    ) -> usize {
        if self.spilled_at.is_none() {
            let index = self.next.records;
            if index < self.stop.records {
                // A route names a row: a record of another generation in the
                // same row and place keeps its route.
                self.rerouted |= records[index].changes.record().id != record.changes.record().id;
                records[index] = SubtreeItems {
                    end: index + 1,
                    ..record
                };
                self.next.records += 1;
                return index;
            }
            self.start_spill();
        }
        let index = self.record_count();
        self.rerouted = true;
        self.spill.subtrees.push(SubtreeItems {
            end: index + 1,
            ..record
        });
        index
    }

    // The record that lies at `index` were the spill in place.
    pub(crate) fn record_mut<'a>(
        &'a mut self,
        records: &'a mut [SubtreeItems],
        index: usize,
    ) -> Option<&'a mut SubtreeItems> {
        match self.spilled_at {
            Some(at) if index >= at.records => self.spill.subtrees.get_mut(index - at.records),
            _ => records.get_mut(index),
        }
    }

    // The passed-down entry that lies at `index` were the spill in place.
    pub(crate) fn passed_down_mut<'a>(
        &'a mut self,
        entries: &'a mut [PassedDown],
        index: usize,
    ) -> Option<&'a mut PassedDown> {
        match self.spilled_at {
            Some(at) if index >= at.passed_down => {
                self.spill.passed_down.get_mut(index - at.passed_down)
            }
            _ => entries.get_mut(index),
        }
    }

    // Puts `entry` in place of the old passed-down entry where the subtree
    // notes its next one, while the old subtree has one there; else into
    // the spill. Returns where the entry would lie, were the spill in place.
    pub(crate) fn place_passed_down(
        &mut self,
        entries: &mut [PassedDown],
        entry: PassedDown,
    ) -> usize {
        if self.spilled_at.is_none() {
            let index = self.next.passed_down;
            if index < self.stop.passed_down {
                entries[index] = entry;
                self.next.passed_down += 1;
                return index;
            }
            self.spilled_at = Some(self.next);
        }
        let index = self.passed_down_count();
        self.spill.passed_down.push(entry);
        index
    }

    // How many passed-down entries the scene would hold up to where the
    // subtree notes its next one, were the spill in place.
    fn passed_down_count(&self) -> usize {
        match self.spilled_at {
            Some(at) => at.passed_down + self.spill.passed_down.len(),
            None => self.next.passed_down,
        }
    }

    // Ends the rewrite of the subtree whose record in `scene` is `record`.
    // When its pushes went on in the spill, or stopped before the old
    // items' end, what it pushed from there takes the place of the old
    // items, records and entries left, and the records that hold the
    // subtree or follow it move by the difference.
    pub(crate) fn finish(&mut self, scene: &mut RasterScene, record: usize) {
        let from = match self.spilled_at {
            Some(at) => at,
            None if self.next == self.stop => return,
            None => self.next,
        };
        let stop = self.stop;
        let order = from.items.order..stop.items.order;
        let reach = (self.reach.get(order.clone())).filter(|_| self.held == UpdatedReach::Held);
        add_changed_runs(
            (scene, &scene.order[order]),
            (&self.spill, &self.spill.order),
            reach,
            self.window,
            &mut self.areas,
        );
        let removed = stop.items.since(from.items);
        let added = self.spill.counts();
        let records = (stop.records - from.records, self.spill.subtrees.len());
        let entries = (
            stop.passed_down - from.passed_down,
            self.spill.passed_down.len(),
        );
        splice_items(scene, (from.items, stop.items), &mut self.spill);
        scene
            .subtrees
            .splice(from.records..stop.records, self.spill.subtrees.drain(..));
        scene.passed_down.splice(
            from.passed_down..stop.passed_down,
            self.spill.passed_down.drain(..),
        );
        let shift = |index: usize, (removed, added): (usize, usize)| index - removed + added;
        for holder in &mut scene.subtrees[..record] {
            if holder.end > record {
                holder.end = shift(holder.end, records);
                holder.stop = holder.stop.shifted(removed, added);
                holder.leaves = None;
            }
        }
        for later in &mut scene.subtrees[from.records + records.1..] {
            later.end = shift(later.end, records);
            later.start = later.start.shifted(removed, added);
            later.stop = later.stop.shifted(removed, added);
            later.passed_down = later.passed_down.map(|index| shift(index, entries));
        }
        // The runs copied in place from the scene the walk started from no
        // longer lie where they did, nor each item where `reach` holds, nor
        // each later record where its route leads.
        scene.kept.clear();
        scene.routes_stale |= records.0 != records.1;
        self.shifted |= records.0 != records.1 || entries.0 != entries.1;
        self.held = UpdatedReach::Lost;
        self.spill.clear();
    }

    // Whether the routes to the records of the subtree the rewrite pushed
    // need to be noted again.
    pub(crate) fn rerouted(&self) -> bool {
        self.rerouted
    }

    // Lets the spill's storage go.
    pub(crate) fn release_spill(&mut self) {
        self.spill = RasterScene::new();
    }

    // The storage of the spill, for a scene built anew.
    pub(crate) fn take_storage(&mut self) -> RasterScene {
        std::mem::take(&mut self.spill)
    }
}

// The items of the run `to..old_stop` of `scene` give way to all of
// `from`'s, in each list and in the draw order, and the order's items after
// the run point where their items now lie.
fn splice_items(
    scene: &mut RasterScene,
    (to, old_stop): (ItemCounts, ItemCounts),
    from: &mut RasterScene,
) {
    let (removed, added) = (old_stop.since(to), from.counts());
    scene
        .shapes
        .splice(to.shapes..old_stop.shapes, from.shapes.drain(..));
    scene
        .images
        .splice(to.images..old_stop.images, from.images.drain(..));
    scene
        .texts
        .splice(to.texts..old_stop.texts, from.texts.drain(..));
    scene
        .shadows
        .splice(to.shadows..old_stop.shadows, from.shadows.drain(..));
    scene.backdrop_blurs.splice(
        to.backdrop_blurs..old_stop.backdrop_blurs,
        from.backdrop_blurs.drain(..),
    );
    let placed = |item: RenderItem, base: ItemCounts| match item {
        RenderItem::Shape(index) => RenderItem::Shape(base.shapes + index),
        RenderItem::Image(index) => RenderItem::Image(base.images + index),
        RenderItem::Text(index) => RenderItem::Text(base.texts + index),
        RenderItem::Shadow(index) => RenderItem::Shadow(base.shadows + index),
        RenderItem::BackdropBlur(index) => RenderItem::BackdropBlur(base.backdrop_blurs + index),
    };
    scene.order.splice(
        to.order..old_stop.order,
        from.order.drain(..).map(|item| placed(item, to)),
    );
    // The items after the run lie after its items in each list.
    let shift = |index: usize, removed: usize, added: usize| index - removed + added;
    for item in &mut scene.order[to.order + added.order..] {
        *item = match *item {
            RenderItem::Shape(index) => {
                RenderItem::Shape(shift(index, removed.shapes, added.shapes))
            }
            RenderItem::Image(index) => {
                RenderItem::Image(shift(index, removed.images, added.images))
            }
            RenderItem::Text(index) => RenderItem::Text(shift(index, removed.texts, added.texts)),
            RenderItem::Shadow(index) => {
                RenderItem::Shadow(shift(index, removed.shadows, added.shadows))
            }
            RenderItem::BackdropBlur(index) => {
                RenderItem::BackdropBlur(shift(index, removed.backdrop_blurs, added.backdrop_blurs))
            }
        };
    }
}
