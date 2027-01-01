// The items a lazy list measured, kept for the next pass of the list.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{SlotId, collections::map::HashMap};
use cranpose_foundation::lazy::{
    LazyItemRoots, LazyListMeasureResult, LazyListMeasuredItem, SmallNodeVec,
};
use cranpose_ui_layout::Axis;
use web_time::Instant;

use super::{LazyItemMeasureContext, LazyListItemMeasureInputs, measure_item_roots};
use crate::subcompose_layout::SubcomposeMeasureScopeImpl;

// The most items the kept list of placed items has room for; a larger one
// grew in a pass that placed far more items than the list shows.
const KEPT_ITEM_LIST_CAPACITY: usize = 256;

#[derive(Default)]
pub(super) struct LazyMeasuredItemCache {
    axis: Option<Axis>,
    cross_axis_bits: u32,
    telemetry: LazyCacheTelemetry,
    pub(super) entries: HashMap<usize, CachedLazyMeasuredItem>,
    focused: Option<(u64, usize)>,
    // The roots of the items that the pass let go of, by the index of each
    // item, which the items it measures fill again; empty between passes.
    rooms: Vec<(usize, Rc<LazyItemRoots>)>,
    // Placeholder swapped into an entry while its matched roots remeasure.
    empty_roots: Option<Rc<LazyItemRoots>>,
    // The list of the items the last pass placed, emptied, for the next.
    item_list: Vec<LazyListMeasuredItem>,
}

pub(super) struct CachedLazyMeasuredItem {
    pub(super) item: LazyListMeasuredItem,
    /// The cross size the item was measured at. A grid cell's changes with
    /// its span, its column and the grid's width.
    cross_axis_bits: u32,
}

#[derive(Clone, Copy, Default)]
struct LazyCacheTelemetry {
    candidate_hits: usize,
    candidate_misses: usize,
    exact_reuses: usize,
    exact_misses: usize,
    dirty_children: usize,
    uncached_measures: usize,
}

impl LazyCacheTelemetry {
    fn has_events(self) -> bool {
        self.candidate_hits > 0
            || self.candidate_misses > 0
            || self.exact_reuses > 0
            || self.exact_misses > 0
            || self.dirty_children > 0
            || self.uncached_measures > 0
    }
}

impl LazyMeasuredItemCache {
    /// The index the item in `slot` was last measured at while focused, the
    /// first place to look for it: a focused item scrolled far from the
    /// viewport is found there without scanning the list.
    pub(super) fn focused_index(&self, slot: u64) -> Option<usize> {
        self.focused
            .filter(|(focused, _)| *focused == slot)
            .map(|(_, index)| index)
    }

    pub(super) fn remember_focused(&mut self, slot: u64, index: usize) {
        self.focused = Some((slot, index));
    }

    fn retain_constraint_scope(&mut self, axis: Axis, cross_axis_size: f32) {
        let cross_axis_bits = normalized_axis_bits(cross_axis_size);
        if self.entries.is_empty() {
            self.axis = Some(axis);
            self.cross_axis_bits = cross_axis_bits;
            return;
        }
        if self.axis != Some(axis) || self.cross_axis_bits != cross_axis_bits {
            self.clear();
            self.axis = Some(axis);
            self.cross_axis_bits = cross_axis_bits;
        }
    }

    pub(super) fn clear(&mut self) {
        self.retain_retained_slots(&|_| false);
    }

    /// Drops what a new measure pass cannot reuse: everything, when the
    /// list's axis or cross size changed, and otherwise the items whose slots
    /// are not `retained`.
    pub(super) fn begin_pass(
        &mut self,
        axis: Axis,
        cross_axis_size: f32,
        retained: &dyn Fn(SlotId) -> bool,
    ) {
        self.retain_constraint_scope(axis, cross_axis_size);
        self.retain_retained_slots(retained);
    }

    /// Keeps only the items whose slots the subcompose state still holds.
    /// An item whose composition was disposed can never be reused, and its
    /// entry would keep the item's whole measured tree alive: an endless list
    /// scrolled past thousands of items kept them all.
    pub(super) fn retain_retained_slots(&mut self, is_retained: &dyn Fn(SlotId) -> bool) {
        let gone = self
            .entries
            .extract_if(|_, cached| !is_retained(SlotId(cached.item.key)));
        for (index, cached) in gone {
            keep_room(&mut self.rooms, index, cached.item.roots);
        }
    }

    pub(super) fn get(
        &self,
        item: &LazyItemMeasureContext,
        node_ids: &SmallNodeVec,
    ) -> Option<&CachedLazyMeasuredItem> {
        self.candidate(item)
            .filter(|cached| cached.item.roots.node_ids == *node_ids)
    }

    pub(super) fn candidate(
        &self,
        item: &LazyItemMeasureContext,
    ) -> Option<&CachedLazyMeasuredItem> {
        let cached = self.entries.get(&item.index)?;
        if cached.item.key != item.key_slot_id
            || cached.item.content_type != item.content_type
            || cached.cross_axis_bits != normalized_axis_bits(item.cross_axis_size)
            || cached.item.roots.measurements.is_none()
        {
            return None;
        }
        Some(cached)
    }

    pub(super) fn remove(&mut self, index: usize) {
        if let Some(cached) = self.entries.remove(&index) {
            keep_room(&mut self.rooms, index, cached.item.roots);
        }
    }

    pub(super) fn insert(&mut self, item: LazyListMeasuredItem, cross_axis_size: f32) {
        let index = item.index;
        let cached = CachedLazyMeasuredItem {
            item,
            cross_axis_bits: normalized_axis_bits(cross_axis_size),
        };
        if let Some(replaced) = self.entries.insert(index, cached) {
            keep_room(&mut self.rooms, index, replaced.item.roots);
        }
    }

    // The roots of an item the pass let go of, for the item it measures at
    // `index`: the item's own, or else those of the nearest item. The hash
    // order in which the pass let its items go then decides nothing.
    pub(super) fn take_room(&mut self, index: usize) -> Option<Rc<LazyItemRoots>> {
        let nearest = self
            .rooms
            .iter()
            .enumerate()
            .min_by_key(|(_, (kept, _))| (kept.abs_diff(index), *kept))
            .map(|(position, _)| position)?;
        Some(self.rooms.swap_remove(nearest).1)
    }

    pub(super) fn take_item_list(&mut self) -> Vec<LazyListMeasuredItem> {
        std::mem::take(&mut self.item_list)
    }

    // Keeps `items`, emptied, as the list the next pass fills.
    pub(super) fn keep_item_list(&mut self, mut items: Vec<LazyListMeasuredItem>) {
        items.clear();
        if items.capacity() <= KEPT_ITEM_LIST_CAPACITY {
            self.item_list = items;
        }
    }

    pub(super) fn record_candidate_hit(&mut self) {
        self.telemetry.candidate_hits += 1;
    }

    fn record_candidate_miss(&mut self) {
        self.telemetry.candidate_misses += 1;
    }

    pub(super) fn record_exact_reuse(&mut self) {
        self.telemetry.exact_reuses += 1;
    }

    pub(super) fn record_exact_miss(&mut self) {
        self.telemetry.exact_misses += 1;
    }

    pub(super) fn record_dirty_children(&mut self) {
        self.telemetry.dirty_children += 1;
    }

    fn take_telemetry(&mut self) -> LazyCacheTelemetry {
        std::mem::take(&mut self.telemetry)
    }

    // Records `count` items a pass kept as they were measured, as the
    // composing pass records each one it reuses.
    pub(super) fn record_retained_reuses(&mut self, count: usize) {
        self.telemetry.candidate_hits += count;
        self.telemetry.exact_reuses += count;
    }

    pub(super) fn take_matched_remeasure(
        &mut self,
        index: usize,
    ) -> (Option<Rc<LazyItemRoots>>, Option<SmallNodeVec>) {
        self.record_candidate_hit();
        self.record_dirty_children();
        let cached = self
            .entries
            .get_mut(&index)
            .expect("RemeasureMatched follows a candidate hit for index in this pass");
        let empty = Rc::clone(self.empty_roots.get_or_insert_with(Rc::default));
        let mut roots = std::mem::replace(&mut cached.item.roots, empty);
        if Rc::get_mut(&mut roots).is_some() {
            (Some(roots), None)
        } else {
            let node_ids = roots.node_ids.clone();
            (None, Some(node_ids))
        }
    }

    pub(super) fn finish_matched_remeasure(
        &mut self,
        context: &LazyItemMeasureContext,
        roots: Rc<LazyItemRoots>,
        main_axis_size: f32,
        cross_axis_size: f32,
    ) -> LazyListMeasuredItem {
        self.record_uncached_measure();
        let main_axis_size = main_axis_size.max(1.0);
        let cross_axis_bits = normalized_axis_bits(context.cross_axis_size);
        if let Some(cached) = self.entries.get_mut(&context.index) {
            cached.item.main_axis_size = main_axis_size;
            cached.item.cross_axis_size = cross_axis_size;
            cached.item.offset = 0.0;
            cached.item.roots = roots;
            if !cached.item.child_cross_offsets.is_empty() {
                cached.item.child_cross_offsets.clear();
            }
            if !cached.item.child_main_sizes.is_empty() {
                cached.item.child_main_sizes.clear();
            }
            cached.cross_axis_bits = cross_axis_bits;
            return cached.item.clone();
        }
        let item = LazyListMeasuredItem::new(
            context.index,
            context.key_slot_id,
            context.content_type,
            main_axis_size,
            cross_axis_size,
            roots,
        );
        self.insert(item.clone(), context.cross_axis_size);
        item
    }

    pub(super) fn record_exact_miss_at(&mut self, index: usize) {
        self.record_candidate_hit();
        self.record_exact_miss();
        self.remove(index);
    }

    pub(super) fn record_uncached_measure(&mut self) {
        self.telemetry.uncached_measures += 1;
    }
}

#[derive(Clone, Copy)]
pub(super) enum ComposeClock {
    Off,
    Telemetry(Instant),
    IdleCost(Instant),
}

impl ComposeClock {
    pub(super) fn start() -> Self {
        if crate::lazy_prefetch::idle_prefetch_passes_run() {
            Self::IdleCost(crate::lazy_prefetch::lazy_prefetch_now())
        } else if cranpose_core::DIAGNOSTICS.lazy_item_telemetry.is_set() {
            Self::Telemetry(crate::lazy_prefetch::lazy_prefetch_now())
        } else {
            Self::Off
        }
    }

    pub(super) fn instant(self) -> Option<Instant> {
        match self {
            Self::Off => None,
            Self::Telemetry(started) | Self::IdleCost(started) => Some(started),
        }
    }

    pub(super) fn finish(self) {
        if let Self::IdleCost(started) = self {
            crate::lazy_prefetch::record_lazy_item_cost(started);
        }
    }
}

pub(super) fn telemetry_now() -> Option<Instant> {
    cranpose_core::DIAGNOSTICS
        .lazy_item_telemetry
        .is_set()
        .then(crate::lazy_prefetch::lazy_prefetch_now)
}

pub(super) fn log_lazy_item_telemetry(
    context: &LazyItemMeasureContext,
    item: &LazyListMeasuredItem,
    measure_start: Option<Instant>,
) {
    if cranpose_core::DIAGNOSTICS.lazy_item_telemetry.is_set()
        && let Some(measure_start) = measure_start
    {
        let elapsed = crate::lazy_prefetch::elapsed_since(measure_start);
        log::warn!(
            "[lazy-item-telemetry] index={} children={} main={:.2} cross={:.2} elapsed_ms={:.2}",
            context.index,
            item.roots.node_ids.len(),
            item.main_axis_size,
            item.cross_axis_size,
            elapsed.as_secs_f64() * 1000.0
        );
    }
}

pub(super) fn remeasure_matched_item(
    scope: &mut SubcomposeMeasureScopeImpl<'_>,
    measured_item_cache: &RefCell<LazyMeasuredItemCache>,
    context: &LazyItemMeasureContext,
    measure_start: Option<Instant>,
) -> LazyListMeasuredItem {
    let (room, node_ids) = measured_item_cache
        .borrow_mut()
        .take_matched_remeasure(context.index);
    let (roots, main_axis_size, cross_axis_size) =
        measure_item_roots(scope, node_ids, room, context);
    let item = measured_item_cache.borrow_mut().finish_matched_remeasure(
        context,
        roots,
        main_axis_size,
        cross_axis_size,
    );
    log_lazy_item_telemetry(context, &item, measure_start);
    item
}

// Whether the item at `index` repeats the key of another item the cache
// holds. The content then keys it by its index.
pub(super) fn note_repeated_key(inputs: &LazyListItemMeasureInputs<'_>, index: usize) -> bool {
    let content = inputs.content;
    let key = content.get_key(index);
    if !key.is_user_key() {
        return false;
    }
    let slot = key.to_slot_id();
    let repeats = inputs
        .measured_item_cache
        .borrow()
        .entries
        .iter()
        .any(|(&held, cached)| {
            cached.item.key == slot
                && held != index
                && held < content.item_count()
                && content.get_key(held) == key
        });
    if repeats {
        content.note_repeated_key(index);
    }
    repeats
}

// The item that `cache` holds for `context`, where its slot composed to the
// same children and none of them needs a new layout. Any other item it holds
// at that index leaves the cache.
pub(super) fn unchanged_item(
    scope: &mut SubcomposeMeasureScopeImpl<'_>,
    cache: &RefCell<LazyMeasuredItemCache>,
    context: &LazyItemMeasureContext,
    children: &SmallNodeVec,
) -> Option<LazyListMeasuredItem> {
    let held = cache.borrow().get(context, children).is_some();
    if held && !scope.children_need_relayout(children) {
        let cache = cache.borrow();
        return cache
            .get(context, children)
            .map(|cached| cached.item.clone());
    }
    cache.borrow_mut().remove(context.index);
    None
}

// Notes that `cache` held no measurement of the item at `index` to keep, and
// lets go of the one it held there, which does not fit.
pub(super) fn note_candidate_miss(cache: &RefCell<LazyMeasuredItemCache>, index: usize) {
    let mut cache = cache.borrow_mut();
    cache.record_candidate_miss();
    cache.remove(index);
}

// Ends a measure pass of the list that placed `result`: lets go of the roots
// no item took again, keeps the list of the placed items for the next pass
// and logs what the pass found in the cache.
pub(super) fn end_lazy_cache_pass(
    result: LazyListMeasureResult,
    measured_item_cache: &Rc<RefCell<LazyMeasuredItemCache>>,
) {
    log_lazy_cache_telemetry(&result, measured_item_cache);
    let mut cache = measured_item_cache.borrow_mut();
    cache.rooms.clear();
    cache.keep_item_list(result.visible_items);
}

fn log_lazy_cache_telemetry(
    result: &LazyListMeasureResult,
    measured_item_cache: &Rc<RefCell<LazyMeasuredItemCache>>,
) {
    if !cranpose_core::DIAGNOSTICS.lazy_cache_telemetry.is_set() {
        return;
    }

    let telemetry = measured_item_cache.borrow_mut().take_telemetry();
    if !telemetry.has_events() {
        return;
    }

    let message = format!(
        "[lazy-cache-telemetry] first={} offset={:.2} visible={} candidate_hits={} candidate_misses={} exact_reuses={} exact_misses={} dirty_children={} uncached_measures={} cache_entries={}",
        result.first_visible_item_index,
        result.first_visible_item_scroll_offset,
        result.visible_items.len(),
        telemetry.candidate_hits,
        telemetry.candidate_misses,
        telemetry.exact_reuses,
        telemetry.exact_misses,
        telemetry.dirty_children,
        telemetry.uncached_measures,
        measured_item_cache.borrow().entries.len(),
    );
    log::warn!("{message}");
}

// Keeps `roots`, of the item at `index`, for an item to fill again when
// nothing else holds them.
fn keep_room(
    rooms: &mut Vec<(usize, Rc<LazyItemRoots>)>,
    index: usize,
    mut roots: Rc<LazyItemRoots>,
) {
    if Rc::get_mut(&mut roots).is_some() {
        rooms.push((index, roots));
    }
}

fn normalized_axis_bits(size: f32) -> u32 {
    if size.is_finite() && size >= 0.0 {
        size.to_bits()
    } else {
        f32::INFINITY.to_bits()
    }
}
