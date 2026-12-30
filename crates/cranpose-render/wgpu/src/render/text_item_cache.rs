use cranpose_core::{
    NodeId,
    collections::id_pages::{IdPages, Vacant},
};
use cranpose_render_common::layer_paint::LayerPaint;
use cranpose_ui_graphics::Rect;

use crate::{
    idle_pool::RecentPeak,
    render::{GlyphInstance, TargetRect, TurnedGlyph, ViewportUniformParams},
    scene::TextDraw,
};

mod keys;
mod load;
mod slab_span;
pub(crate) use keys::{CachedPlainAlignment, ExactPlainDraw, PlainCutKind, extend_moved_glyphs};
use keys::{
    ContentKey, ExactKey, ExtraStyle, NO_EXTRA_STYLE, PaintPresence, fast_plain_target_bounds,
};
use load::Load;
use slab_span::{Order, SlabSpan, close_gaps};

// Coordinates well inside f32's exact integer range so translating a cached
// whole-pixel glyph rect by an integer origin delta matches `origin + glyph.x`
// bit for bit.
pub(crate) const MAX_EXACT_ORIGIN: f32 = 8_388_608.0;

const NO_ENTRY: u32 = u32::MAX;
const NO_PAINT: u32 = u32::MAX;
// Bound per-item glyph quad caching so oversized full-screen sweeps (such as
// 100k+ static text walls on Frame 0) do not bloat CPU RAM with quads that
// overflow the cache or get evicted on partial-damage frames, while keeping
// active dynamic screens (up to patchwork T17 / gauntlet T16) fully cached.
pub(crate) const MAX_TEXT_ITEM_CACHE_ENTRIES: usize = 32_768;
const MAX_TEXT_ITEM_CACHE_INSTANCES: usize = 196_608;
// Frames an entry may go undrawn and still serve its text. Longer than the
// glyph runs' span, which frees their quads: the entries' storage follows
// the busiest recent frames whatever the span, and texts that come back on
// screen after 62 to 84 frames still find their entry.
const TEXT_ITEM_IDLE_FRAMES: usize = 90;
// Sentinel or synthetic ids far above real node ranges skip the radix table so
// `IdPages`'s directory vector stays small.
pub(crate) const MAX_INDEXED_NODE_ID: usize = 1 << 22;

#[derive(Clone, Copy)]
struct EntryIndex(u32);

impl Vacant for EntryIndex {
    fn vacant() -> Self {
        Self(NO_ENTRY)
    }

    fn is_vacant(&self) -> bool {
        self.0 == NO_ENTRY
    }
}

#[derive(Clone, Copy)]
enum ExactDraw {
    Empty,
    // The run's quads, moved by this from where they lie in `plain`.
    WholePlain(ExactPlainDraw, [f32; 2]),
    // The run's `glyph_reach`-only cut quads in `exact_plain`, aligned and
    // un-scissored, shifted by `moved` from `origin` with tight `rel_bounds`.
    ReachCutPlain {
        bounds: TargetRect,
        moved: [f32; 2],
        origin: [f32; 2],
        rel_bounds: [i16; 4],
    },
    ClippedPlain(ExactPlainDraw),
    Turned {
        scissor: TargetRect,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryState {
    // Slab holds valid glyphs; not yet read by a later frame.
    Fresh,
    // Slab holds valid glyphs and has served at least one hit on a later frame.
    Hot,
    // Content changed before the previous write served a hit; `content` tracks
    // the latest key without copying glyphs until a later frame repeats it.
    Volatile,
}

#[repr(C)]
struct TextItemEntry {
    // Cache line 0 (bytes 0..64): all fields read on every `lookup()` before
    // checking exact placement, pinned by `#[repr(C)]` so rustc does not move
    // 1-byte `state`/`paint` onto a trailing cache line.
    content: ContentKey,
    last_frame: u64,
    run: SlabSpan,
    // Reusable slot owned by this entry in `TextItemCache::paints`, kept
    // across transitions to `LayerPaint::NONE` so toggling alpha never leaks.
    paint_slot: u32,
    extra_style_slot: u32,
    state: EntryState,
    paint: PaintPresence,
    // Cold/exact fields.
    exact_key: ExactKey,
    exact: Option<ExactDraw>,
    base_origin: [f32; 2],
    run_bounds: [i32; 4],
    exact_plain: SlabSpan,
    exact_turned: SlabSpan,
    node: NodeId,
}

impl TextItemEntry {
    fn load(&self) -> Load {
        Load {
            entries: 1,
            plain: self.run.len as usize,
            exact_plain: self.exact_plain.len as usize,
            exact_turned: self.exact_turned.len as usize,
        }
    }

    // Takes `exact` for the text's last draw. Quads cut for the one before it
    // serve no draw again.
    fn set_exact(&mut self, exact: ExactDraw) {
        if !matches!(
            exact,
            ExactDraw::ClippedPlain(_) | ExactDraw::ReachCutPlain { .. }
        ) {
            self.exact_plain.len = 0;
        }
        if !matches!(exact, ExactDraw::Turned { .. }) {
            self.exact_turned.len = 0;
        }
        self.exact = Some(exact);
    }

    // Drops the quads that were cut or turned for the text's last place.
    fn forget_place(&mut self) {
        if self.exact_plain.len > 0 || self.exact_turned.len > 0 {
            self.exact_plain.len = 0;
            self.exact_turned.len = 0;
            self.exact = None;
        }
    }

    // How many frames before `frame` drew the text last.
    fn age(&self, frame: u64) -> usize {
        usize::try_from(frame.saturating_sub(self.last_frame)).unwrap_or(usize::MAX)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ExactHit<'a> {
    Empty,
    Plain {
        instances: &'a [GlyphInstance],
        moved: [f32; 2],
        draw: ExactPlainDraw,
    },
    Turned {
        instances: &'a [TurnedGlyph],
        scissor: TargetRect,
    },
}

pub(crate) enum TextItemHit<'a> {
    Exact(ExactHit<'a>),
    Content(u32),
    Miss,
}

// Where the quads of a run to store lie.
#[derive(Clone, Copy)]
pub(crate) enum RunQuads<'a> {
    // In a list of the frame.
    Listed(&'a [GlyphInstance]),
    // In the cache's own list, from here to its end.
    Tail(usize),
}

pub(crate) struct StoreTextItem<'a> {
    pub(crate) text_draw: &'a TextDraw,
    pub(crate) logical: Rect,
    pub(crate) viewport: &'a ViewportUniformParams,
    pub(crate) root_scale: f32,
    pub(crate) base_origin: [f32; 2],
    pub(crate) run_bounds: [i32; 4],
}

// Per-node cache of pre-built glyph instances and latest prepared draw
// commands (plain, clipped plain, and transformed). Indexed densely by
// `NodeId` through `IdPages` into `entries`; each entry owns one reusable
// paint slot and overwrites its slabs in place when lengths fit.
#[derive(Default)]
pub(crate) struct TextItemCache {
    index: IdPages<EntryIndex, 128, 128>,
    entries: Vec<TextItemEntry>,
    plain: Vec<GlyphInstance>,
    exact_plain: Vec<GlyphInstance>,
    exact_turned: Vec<TurnedGlyph>,
    paints: Vec<LayerPaint>,
    extra_styles: Vec<ExtraStyle>,
    atlas_generation: u64,
    frame: u64,
    seen_entries: u64,
    seen_instances: u64,
    seen_exact_plain: u64,
    seen_exact_turned: u64,
    entry_peak: RecentPeak,
    plain_peak: RecentPeak,
    exact_plain_peak: RecentPeak,
    exact_turned_peak: RecentPeak,
    order: Order,
    // Set when the current frame exceeds `MAX_TEXT_ITEM_CACHE_ENTRIES` so a
    // single full-screen burst does not populate and thrash the cache.
    suppress_stores: bool,
}

impl TextItemCache {
    pub(crate) fn set_frame_text_count(&mut self, total_texts: usize) {
        self.suppress_stores = total_texts > MAX_TEXT_ITEM_CACHE_ENTRIES;
    }

    #[inline]
    pub(super) fn stores_suppressed(&self) -> bool {
        self.suppress_stores
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn paint_slots(&self) -> u32 {
        u32::try_from(self.paints.len()).unwrap_or(u32::MAX)
    }

    pub(crate) fn begin_frame(&mut self, atlas_generation: u64) {
        self.frame = self.frame.wrapping_add(1);
        self.entry_peak.reach(self.seen_entries);
        self.plain_peak.reach(self.seen_instances);
        self.exact_plain_peak.reach(self.seen_exact_plain);
        self.exact_turned_peak.reach(self.seen_exact_turned);
        self.seen_entries = 0;
        self.seen_instances = 0;
        self.seen_exact_plain = 0;
        self.seen_exact_turned = 0;
        self.entry_peak.end_frame();
        self.plain_peak.end_frame();
        self.exact_plain_peak.end_frame();
        self.exact_turned_peak.end_frame();
        if self.atlas_generation != atlas_generation {
            self.reset_for_atlas(atlas_generation);
            return;
        }
        if self.entries.is_empty() {
            return;
        }
        let peak = |list: &RecentPeak| usize::try_from(list.value()).unwrap_or(usize::MAX);
        let peak = Load {
            entries: peak(&self.entry_peak),
            plain: peak(&self.plain_peak),
            exact_plain: peak(&self.exact_plain_peak),
            exact_turned: peak(&self.exact_turned_peak),
        };
        if peak.entries == 0 {
            self.clear();
            self.shrink(Load::default());
            return;
        }
        let (held, limit) = (self.held(), peak.limit());
        let texts_fit = self.paints.len() <= limit.entries
            && self.extra_styles.len() <= limit.entries
            && held.texts_fit(limit);
        let places_fit = held.places_fit(limit);
        if !texts_fit {
            self.keep_latest_texts(limit.kept());
        }
        if !places_fit {
            self.keep_latest_places(limit.kept());
        }
        if !texts_fit || !places_fit {
            self.shrink(limit);
        }
    }

    fn held(&self) -> Load {
        Load {
            entries: self.entries.len(),
            plain: self.plain.len(),
            exact_plain: self.exact_plain.len(),
            exact_turned: self.exact_turned.len(),
        }
    }

    // How many of the latest frames `fits` has room for, by the texts that each
    // one drew last.
    fn latest_ages(&self, fits: impl Fn(Load) -> bool) -> usize {
        let mut drawn = [Load::default(); TEXT_ITEM_IDLE_FRAMES + 1];
        for entry in &self.entries {
            if let Some(load) = drawn.get_mut(entry.age(self.frame)) {
                load.add(entry.load());
            }
        }
        let mut kept = Load::default();
        let ages = drawn.into_iter().take_while(|&load| {
            kept.add(load);
            fits(kept)
        });
        ages.count()
    }

    // Keeps the texts that were drawn last, as many as `room` holds, and closes
    // the gaps that the others leave.
    #[inline(never)]
    fn keep_latest_texts(&mut self, room: Load) {
        let ages = self.latest_ages(|load| load.texts_fit(room));
        for slot in (0..self.entries.len()).rev() {
            if self.entries[slot].age(self.frame) < ages {
                continue;
            }
            let dropped = self.entries.swap_remove(slot);
            let mut freed = EntryIndex::vacant();
            self.index
                .update(dropped.node.0, |at| std::mem::swap(at, &mut freed));
            if let Some(moved) = self.entries.get(slot)
                && let Some(at) = self.index.entry_mut(moved.node.0)
            {
                *at = freed;
            }
        }
        let (entries, order) = (&mut self.entries, &mut self.order);
        close_gaps(&mut self.plain, entries, order, |entry| &mut entry.run);
        compact_slot_vec(
            &mut self.order,
            &mut self.entries,
            &mut self.paints,
            NO_PAINT,
            |entry| &mut entry.paint_slot,
        );
        if !self.extra_styles.is_empty() {
            compact_slot_vec(
                &mut self.order,
                &mut self.entries,
                &mut self.extra_styles,
                NO_EXTRA_STYLE,
                |entry| &mut entry.extra_style_slot,
            );
        }
    }

    // The same for the quads that were cut or turned for a text's last place.
    // A text without them stays, and its next draw makes them from its run.
    #[inline(never)]
    fn keep_latest_places(&mut self, room: Load) {
        let ages = self.latest_ages(|load| load.places_fit(room));
        for entry in &mut self.entries {
            if entry.age(self.frame) >= ages {
                entry.forget_place();
            }
        }
        let (entries, order) = (&mut self.entries, &mut self.order);
        close_gaps(&mut self.exact_plain, entries, order, |entry| {
            &mut entry.exact_plain
        });
        close_gaps(&mut self.exact_turned, entries, order, |entry| {
            &mut entry.exact_turned
        });
    }

    #[inline]
    pub(crate) fn sync_atlas(&mut self, atlas_generation: u64) {
        if self.atlas_generation != atlas_generation {
            self.reset_for_atlas(atlas_generation);
        }
    }

    #[inline(never)]
    fn reset_for_atlas(&mut self, atlas_generation: u64) {
        self.atlas_generation = atlas_generation;
        self.clear();
    }

    fn clear(&mut self) {
        self.index = IdPages::default();
        self.entries.clear();
        self.plain.clear();
        self.exact_plain.clear();
        self.exact_turned.clear();
        self.paints.clear();
        self.extra_styles.clear();
    }

    // Gives back most of the memory of lists that grew far past `limit`. Each
    // one fills up to it again, and past it by what one frame stores.
    fn shrink(&mut self, limit: Load) {
        shrink_past(&mut self.entries, limit.entries);
        shrink_past(&mut self.plain, limit.plain);
        shrink_past(&mut self.exact_plain, limit.exact_plain);
        shrink_past(&mut self.exact_turned, limit.exact_turned);
        shrink_past(&mut self.paints, limit.entries);
        shrink_past(&mut self.extra_styles, limit.entries);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn lookup(
        &mut self,
        text_draw: &TextDraw,
        logical: Rect,
        viewport: &ViewportUniformParams,
        root_scale: f32,
    ) -> TextItemHit<'_> {
        let node_id = text_draw.node_id.0;
        if node_id >= MAX_INDEXED_NODE_ID {
            return TextItemHit::Miss;
        }
        let Some(&slot) = self.index.entry(node_id) else {
            return TextItemHit::Miss;
        };
        if slot.is_vacant() {
            return TextItemHit::Miss;
        }
        let entry = &mut self.entries[slot.0 as usize];
        if entry.state == EntryState::Volatile
            || entry.age(self.frame) > TEXT_ITEM_IDLE_FRAMES
            || !entry.content.matches(
                text_draw,
                root_scale,
                (entry.paint, entry.paint_slot, entry.extra_style_slot),
                (&self.paints, &self.extra_styles),
            )
        {
            return TextItemHit::Miss;
        }
        if entry.last_frame != self.frame {
            entry.last_frame = self.frame;
            entry.state = EntryState::Hot;
            self.seen_entries += 1;
            self.seen_instances += u64::from(entry.run.len);
            self.seen_exact_plain += u64::from(entry.exact_plain.len);
            self.seen_exact_turned += u64::from(entry.exact_turned.len);
        }
        if let Some(exact) = entry.exact
            && entry.exact_key.matches(text_draw, logical, viewport)
        {
            return TextItemHit::Exact(match exact {
                ExactDraw::Empty => ExactHit::Empty,
                ExactDraw::WholePlain(draw, moved) => ExactHit::Plain {
                    instances: &self.plain[entry.run.range()],
                    moved,
                    draw,
                },
                ExactDraw::ReachCutPlain { bounds, moved, .. } => ExactHit::Plain {
                    instances: &self.exact_plain[entry.exact_plain.range()],
                    moved,
                    draw: ExactPlainDraw {
                        alignment: CachedPlainAlignment::Aligned,
                        scissor: None,
                        bounds,
                    },
                },
                ExactDraw::ClippedPlain(draw) => ExactHit::Plain {
                    instances: &self.exact_plain[entry.exact_plain.range()],
                    moved: [0.0; 2],
                    draw,
                },
                ExactDraw::Turned { scissor } => ExactHit::Turned {
                    instances: &self.exact_turned[entry.exact_turned.range()],
                    scissor,
                },
            });
        }
        TextItemHit::Content(slot.0)
    }

    #[inline]
    pub(crate) fn run_meta(&self, slot: u32) -> ([f32; 2], [i32; 4], usize) {
        let entry = &self.entries[slot as usize];
        (entry.base_origin, entry.run_bounds, entry.run.len as usize)
    }

    // Fast path for a moving plain text whose previous draw was an aligned
    // uncut `WholePlain` or a `glyph_reach`-only `ReachCutPlain` at the same
    // height: shifts into `out` and updates the entry in one slot access.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn try_emit_fast_plain(
        &mut self,
        slot: u32,
        (text_draw, logical, origin, origin_i32): (&TextDraw, Rect, [f32; 2], Option<[i32; 2]>),
        (viewport, root_scale): (&ViewportUniformParams, f32),
        out: &mut Vec<GlyphInstance>,
    ) -> Option<(TargetRect, usize)> {
        if !viewport.transform.is_identity() {
            return None;
        }
        let entry = &mut self.entries[slot as usize];
        if entry.exact_key.logical[3] != logical.height.to_bits() {
            return None;
        }
        let (is_reach_cut, src_origin, rel_bounds) = match entry.exact? {
            ExactDraw::WholePlain(
                ExactPlainDraw {
                    alignment: CachedPlainAlignment::Aligned,
                    scissor: None,
                    ..
                },
                _,
            ) => (false, entry.base_origin, entry.run_bounds),
            ExactDraw::ReachCutPlain {
                origin: cut_origin,
                rel_bounds,
                ..
            } => (true, cut_origin, rel_bounds.map(i32::from)),
            _ => return None,
        };
        let bounds = fast_plain_target_bounds(
            (origin, origin_i32),
            rel_bounds,
            text_draw.clip(),
            viewport,
            root_scale,
        )?;
        let moved = [origin[0] - src_origin[0], origin[1] - src_origin[1]];
        let src = if !is_reach_cut {
            &self.plain[entry.run.range()]
        } else {
            &self.exact_plain[entry.exact_plain.range()]
        };
        let count = src.len();
        extend_moved_glyphs(out, src, moved);
        entry
            .exact_key
            .update_identity(text_draw, logical, viewport);
        match &mut entry.exact {
            Some(ExactDraw::WholePlain(draw, prev_moved)) => {
                draw.bounds = bounds;
                *prev_moved = moved;
            }
            Some(ExactDraw::ReachCutPlain {
                bounds: prev_bounds,
                moved: prev_moved,
                ..
            }) => {
                *prev_bounds = bounds;
                *prev_moved = moved;
            }
            _ => {}
        }
        Some((bounds, count))
    }

    #[inline]
    pub(crate) fn run_instances(&self, slot: u32) -> &[GlyphInstance] {
        let entry = &self.entries[slot as usize];
        &self.plain[entry.run.range()]
    }

    // Shifts the cached run to `origin`, appends to `out`, and records `draw`
    // so a subsequent frame at the same origin hits `Exact` with no shift.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn shift_whole_plain_in_place(
        &mut self,
        slot: u32,
        origin: [f32; 2],
        (text_draw, logical, viewport): (&TextDraw, Rect, &ViewportUniformParams),
        draw: ExactPlainDraw,
        out: &mut Vec<GlyphInstance>,
    ) {
        let entry = &mut self.entries[slot as usize];
        let range = entry.run.range();
        let moved = [
            origin[0] - entry.base_origin[0],
            origin[1] - entry.base_origin[1],
        ];
        extend_moved_glyphs(out, &self.plain[range], moved);
        entry.exact_key = ExactKey::of(text_draw, logical, viewport);
        entry.set_exact(ExactDraw::WholePlain(draw, moved));
    }

    #[inline]
    pub(crate) fn remember_exact_empty(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, &ViewportUniformParams),
    ) {
        if let Some(entry) = self.entries.get_mut(slot as usize) {
            entry.exact_key = ExactKey::of(text_draw, logical, viewport);
            entry.set_exact(ExactDraw::Empty);
        }
    }

    #[inline]
    pub(crate) fn remember_exact_plain(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, &ViewportUniformParams),
        draw: ExactPlainDraw,
        cut_kind: PlainCutKind,
        instances: &[GlyphInstance],
    ) {
        if self.suppress_stores {
            return;
        }
        let Some(entry) = self.entries.get_mut(slot as usize) else {
            return;
        };
        if instances.len() > entry.exact_plain.cap as usize
            && self.exact_plain.len().saturating_add(instances.len())
                > MAX_TEXT_ITEM_CACHE_INSTANCES
        {
            return;
        }
        let old_len = entry.exact_plain.len;
        if entry
            .exact_plain
            .write_slice(&mut self.exact_plain, instances)
        {
            entry.exact_key = ExactKey::of(text_draw, logical, viewport);
            let exact = match cut_kind {
                PlainCutKind::ReachCut { origin, rel_bounds } => ExactDraw::ReachCutPlain {
                    bounds: draw.bounds,
                    moved: [0.0; 2],
                    origin,
                    rel_bounds,
                },
                PlainCutKind::Clipped => ExactDraw::ClippedPlain(draw),
            };
            entry.set_exact(exact);
            if entry.exact_plain.len > old_len {
                self.seen_exact_plain += u64::from(entry.exact_plain.len - old_len);
            }
        }
    }

    #[inline]
    pub(crate) fn remember_exact_turned(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, &ViewportUniformParams),
        scissor: TargetRect,
        instances: &[TurnedGlyph],
    ) {
        let Some(entry) = self.entries.get_mut(slot as usize) else {
            return;
        };
        let old_len = entry.exact_turned.len;
        if entry
            .exact_turned
            .write_slice(&mut self.exact_turned, instances)
        {
            entry.exact_key = ExactKey::of(text_draw, logical, viewport);
            entry.set_exact(ExactDraw::Turned { scissor });
            if entry.exact_turned.len > old_len {
                self.seen_exact_turned += u64::from(entry.exact_turned.len - old_len);
            }
        }
    }

    // The quads of the stored runs, for a text to write its own after them
    // before it is stored as a [`RunQuads::Tail`] or takes them back.
    pub(crate) fn quads(&mut self) -> &mut Vec<GlyphInstance> {
        &mut self.plain
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn can_store(&self, item: &StoreTextItem<'_>) -> bool {
        !self.suppress_stores
            && item.base_origin[0].abs() < MAX_EXACT_ORIGIN
            && item.base_origin[1].abs() < MAX_EXACT_ORIGIN
            && item.text_draw.node_id.0 < MAX_INDEXED_NODE_ID
    }

    // Stores the run `quads` as `item`, whose draw at its present place `exact`
    // tells. `None` when the cache takes no such text: a tail lies there still.
    #[inline(never)]
    pub(crate) fn store(
        &mut self,
        item: &StoreTextItem<'_>,
        quads: RunQuads<'_>,
        exact: Option<ExactPlainDraw>,
    ) -> Option<u32> {
        if !self.can_store(item) {
            return None;
        }
        let (stored, len) = match quads {
            RunQuads::Listed(quads) => (self.plain.len(), quads.len()),
            RunQuads::Tail(start) => (start, self.plain.len() - start),
        };
        let run_len = u32::try_from(len).ok()?;
        let existing = self
            .index
            .entry(item.text_draw.node_id.0)
            .copied()
            .filter(|slot| !slot.is_vacant());
        if let Some(slot) = existing
            && self.try_update_volatile(slot, item)
        {
            return None;
        }
        let same_content = existing.is_some_and(|slot| {
            let entry = &self.entries[slot.0 as usize];
            entry.content.matches(
                item.text_draw,
                item.root_scale,
                (entry.paint, entry.paint_slot, entry.extra_style_slot),
                (&self.paints, &self.extra_styles),
            )
        });
        let style = self.store_style(item.text_draw, existing);
        let content = ContentKey::of(item.text_draw, item.root_scale);
        let (exact_key, exact) = match exact {
            Some(draw) => (
                ExactKey::of(item.text_draw, item.logical, item.viewport),
                Some(ExactDraw::WholePlain(draw, [0.0; 2])),
            ),
            None if len == 0 => (
                ExactKey::of(item.text_draw, item.logical, item.viewport),
                Some(ExactDraw::Empty),
            ),
            None => (ExactKey::EMPTY, None),
        };
        let described = (content, style, exact_key, exact, item);
        let run = (quads, stored, run_len);
        match existing {
            Some(slot) => self
                .update_entry(slot.0 as usize, same_content, described, run)
                .then_some(slot.0),
            None => self.add_entry(described, run),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn store_style(
        &mut self,
        text_draw: &TextDraw,
        existing: Option<EntryIndex>,
    ) -> (PaintPresence, u32, u32) {
        let prev_paint = existing.map_or(NO_PAINT, |slot| self.entries[slot.0 as usize].paint_slot);
        if text_draw.is_plain_extra() {
            return (PaintPresence::None, prev_paint, NO_EXTRA_STYLE);
        }
        self.store_non_plain_style(text_draw, existing, prev_paint)
    }

    fn try_update_volatile(&mut self, slot: EntryIndex, item: &StoreTextItem<'_>) -> bool {
        let slot_index = slot.0 as usize;
        let entry = &self.entries[slot_index];
        let idle_expired = self.frame.saturating_sub(entry.last_frame)
            > super::text_glyph_cache::TEXT_GLYPH_RUN_IDLE_FRAMES;
        if entry.state != EntryState::Volatile
            || idle_expired
            || entry.content.text_hash == item.text_draw.text_render_hash()
        {
            return false;
        }
        let (paint, paint_slot, extra_style_slot) = self.store_style(item.text_draw, Some(slot));
        let entry = &mut self.entries[slot_index];
        if entry.last_frame != self.frame {
            entry.last_frame = self.frame;
            self.seen_entries += 1;
        }
        entry.content = ContentKey::of(item.text_draw, item.root_scale);
        entry.paint = paint;
        entry.paint_slot = paint_slot;
        entry.extra_style_slot = extra_style_slot;
        true
    }

    #[inline]
    fn add_entry(
        &mut self,
        (content, (paint, paint_slot, extra_style_slot), exact_key, exact, item): (
            ContentKey,
            (PaintPresence, u32, u32),
            ExactKey,
            Option<ExactDraw>,
            &StoreTextItem<'_>,
        ),
        (quads, stored, run_len): (RunQuads<'_>, usize, u32),
    ) -> Option<u32> {
        if self.entries.len() >= MAX_TEXT_ITEM_CACHE_ENTRIES
            || stored.saturating_add(run_len as usize) > MAX_TEXT_ITEM_CACHE_INSTANCES
        {
            return None;
        }
        let entry_index = u32::try_from(self.entries.len()).ok()?;
        let run_start = u32::try_from(stored).ok()?;
        if let RunQuads::Listed(quads) = quads {
            self.plain.extend_from_slice(quads);
        }
        self.entries.push(TextItemEntry {
            node: item.text_draw.node_id,
            content,
            paint,
            paint_slot,
            extra_style_slot,
            base_origin: item.base_origin,
            run: SlabSpan {
                start: run_start,
                len: run_len,
                cap: run_len,
            },
            run_bounds: item.run_bounds,
            exact_key,
            exact,
            exact_plain: SlabSpan::default(),
            exact_turned: SlabSpan::default(),
            last_frame: self.frame,
            state: EntryState::Fresh,
        });
        self.index.update(item.text_draw.node_id.0, |slot| {
            *slot = EntryIndex(entry_index);
        });
        self.seen_entries += 1;
        self.seen_instances += u64::from(run_len);
        Some(entry_index)
    }

    fn update_entry(
        &mut self,
        slot_index: usize,
        same_content: bool,
        (content, (paint, paint_slot, extra_style_slot), exact_key, exact, item): (
            ContentKey,
            (PaintPresence, u32, u32),
            ExactKey,
            Option<ExactDraw>,
            &StoreTextItem<'_>,
        ),
        (quads, stored, run_len): (RunQuads<'_>, usize, u32),
    ) -> bool {
        let entry = &mut self.entries[slot_index];
        let idle_expired = self.frame.saturating_sub(entry.last_frame)
            > super::text_glyph_cache::TEXT_GLYPH_RUN_IDLE_FRAMES;
        let next_state = match entry.state {
            EntryState::Hot => EntryState::Fresh,
            EntryState::Fresh => {
                if !idle_expired
                    && entry.content.text_hash != content.text_hash
                    && entry.last_frame != self.frame
                {
                    EntryState::Volatile
                } else {
                    EntryState::Fresh
                }
            }
            EntryState::Volatile => {
                if idle_expired || (same_content && entry.last_frame != self.frame) {
                    EntryState::Fresh
                } else {
                    EntryState::Volatile
                }
            }
        };
        if next_state == EntryState::Volatile {
            if entry.last_frame != self.frame {
                entry.last_frame = self.frame;
                self.seen_entries += 1;
            }
            entry.state = EntryState::Volatile;
            entry.content = content;
            entry.paint = paint;
            entry.paint_slot = paint_slot;
            entry.extra_style_slot = extra_style_slot;
            entry.run.len = 0;
            entry.exact_plain.len = 0;
            entry.exact_turned.len = 0;
            entry.exact_key = ExactKey::EMPTY;
            entry.exact = None;
            return false;
        }
        if entry.last_frame != self.frame {
            entry.last_frame = self.frame;
            self.seen_entries += 1;
            self.seen_instances += u64::from(run_len);
        } else {
            self.seen_instances += u64::from(run_len.saturating_sub(entry.run.len));
        }
        if run_len <= entry.run.cap {
            let start = entry.run.start as usize;
            match quads {
                RunQuads::Listed(quads) => {
                    self.plain[start..start + quads.len()].copy_from_slice(quads);
                }
                RunQuads::Tail(from) => {
                    self.plain.copy_within(from.., start);
                    self.plain.truncate(from);
                }
            }
        } else {
            if stored.saturating_add(run_len as usize) > MAX_TEXT_ITEM_CACHE_INSTANCES {
                return false;
            }
            let Ok(run_start) = u32::try_from(stored) else {
                return false;
            };
            if let RunQuads::Listed(quads) = quads {
                self.plain.extend_from_slice(quads);
            }
            entry.run.start = run_start;
            entry.run.cap = run_len;
        }
        entry.state = EntryState::Fresh;
        entry.content = content;
        entry.paint = paint;
        entry.paint_slot = paint_slot;
        entry.extra_style_slot = extra_style_slot;
        entry.base_origin = item.base_origin;
        entry.run.len = run_len;
        entry.run_bounds = item.run_bounds;
        entry.exact_plain.len = 0;
        entry.exact_turned.len = 0;
        entry.exact_key = exact_key;
        entry.exact = exact;
        true
    }

    // Stores non-plain paint and/or exact color/scale in existing slots when
    // present, preserving `prev_paint` even when paint returns to `NONE`.
    #[cold]
    #[inline(never)]
    fn store_non_plain_style(
        &mut self,
        text_draw: &TextDraw,
        existing: Option<EntryIndex>,
        prev_paint: u32,
    ) -> (PaintPresence, u32, u32) {
        let paint = text_draw.layer_paint();
        let (paint_slot, paint_presence) = if *paint == LayerPaint::NONE {
            (prev_paint, PaintPresence::None)
        } else if prev_paint != NO_PAINT
            && let Some(kept) = self.paints.get_mut(prev_paint as usize)
        {
            kept.clone_from(paint);
            (prev_paint, PaintPresence::Stored)
        } else if let Ok(slot) = u32::try_from(self.paints.len()) {
            self.paints.push(paint.clone());
            (slot, PaintPresence::Stored)
        } else {
            (prev_paint, PaintPresence::None)
        };
        let extra_style_slot = if !text_draw.has_exact_color_or_scale() {
            NO_EXTRA_STYLE
        } else {
            let prev_extra = existing.map_or(NO_EXTRA_STYLE, |slot| {
                self.entries[slot.0 as usize].extra_style_slot
            });
            let style = ExtraStyle::of(text_draw);
            if prev_extra != NO_EXTRA_STYLE
                && let Some(kept) = self.extra_styles.get_mut(prev_extra as usize)
            {
                *kept = style;
                prev_extra
            } else if let Ok(slot) = u32::try_from(self.extra_styles.len()) {
                self.extra_styles.push(style);
                slot
            } else {
                NO_EXTRA_STYLE
            }
        };
        (paint_presence, paint_slot, extra_style_slot)
    }
}

fn compact_slot_vec<T>(
    order: &mut Order,
    entries: &mut [TextItemEntry],
    items: &mut Vec<T>,
    sentinel: u32,
    mut slot_of: impl FnMut(&mut TextItemEntry) -> &mut u32,
) {
    order.clear();
    for (owner, entry) in (0u32..).zip(entries.iter_mut()) {
        let slot = *slot_of(entry);
        if slot != sentinel {
            order.push((slot, owner));
        }
    }
    order.sort_unstable();
    for (to, &(slot, owner)) in (0..).zip(order.iter()) {
        items.swap(to as usize, slot as usize);
        *slot_of(&mut entries[owner as usize]) = to;
    }
    items.truncate(order.len());
}

// A push past the capacity doubles it, so a list that holds what is allowed has
// room for twice `limit` at most, if not for a frame that stored far more.
fn shrink_past<T>(list: &mut Vec<T>, limit: usize) {
    let room = limit.saturating_mul(2);
    if list.capacity() > room {
        list.shrink_to(room);
    }
}
