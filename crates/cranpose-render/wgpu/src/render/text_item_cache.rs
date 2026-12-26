use cranpose_core::{
    NodeId,
    collections::id_pages::{IdPages, Vacant},
};
use cranpose_render_common::layer_paint::LayerPaint;
use cranpose_ui_graphics::Rect;

use crate::{
    idle_pool::RecentPeak,
    render::{GlyphInstance, GlyphQuads, TargetRect, TurnedGlyph, ViewportUniformParams},
    scene::TextDraw,
};

// Coordinates well inside f32's exact integer range so translating a cached
// whole-pixel glyph rect by an integer origin delta matches `origin + glyph.x`
// bit for bit.
pub(crate) const MAX_EXACT_ORIGIN: f32 = 8_388_608.0;

const NO_ENTRY: u32 = u32::MAX;
const NO_PAINT: u32 = u32::MAX;
const MIN_ENTRY_TRIM: usize = 512;
const MIN_PLAIN_TRIM: usize = 8192;
const MIN_EXACT_TRIM: usize = 2048;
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
const TEXT_ITEM_IDLE_FRAMES: u64 = 90;
// Sentinel or synthetic ids far above real node ranges skip the radix table so
// `IdPages`'s directory vector stays small.
pub(crate) const MAX_INDEXED_NODE_ID: usize = 1 << 22;

const FLAG_SNAPPED: u8 = 1 << 0;
const FLAG_HAS_CLIP: u8 = 1 << 1;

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedPlainAlignment {
    Plain,
    Aligned,
}

impl CachedPlainAlignment {
    #[inline]
    pub(crate) fn of(quads: GlyphQuads) -> Self {
        match quads {
            GlyphQuads::Aligned => Self::Aligned,
            GlyphQuads::Plain | GlyphQuads::Turned => Self::Plain,
        }
    }

    #[inline]
    pub(crate) fn quads(self) -> GlyphQuads {
        match self {
            Self::Aligned => GlyphQuads::Aligned,
            Self::Plain => GlyphQuads::Plain,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ExactPlainDraw {
    pub(crate) alignment: CachedPlainAlignment,
    pub(crate) scissor: Option<TargetRect>,
    pub(crate) bounds: TargetRect,
}

#[derive(Clone, Copy)]
enum ExactDraw {
    Empty,
    // The run's quads, moved by this from where they lie in the cache.
    WholePlain(ExactPlainDraw, [f32; 2]),
    ClippedPlain(ExactPlainDraw),
    Turned { scissor: TargetRect },
}

#[derive(Clone, Copy)]
struct ContentKey {
    text_hash: u64,
    style_hash: u64,
    layout_id: u32,
    font_size: u32,
    scale: u32,
    root_scale: u32,
    color: [u32; 4],
    has_paint: bool,
}

impl ContentKey {
    fn of(text_draw: &TextDraw, root_scale: f32, has_paint: bool) -> Self {
        Self {
            text_hash: text_draw.text_render_hash(),
            style_hash: text_draw.style_hash,
            layout_id: text_draw.layout.id(),
            font_size: text_draw.font_size.to_bits(),
            scale: text_draw.scale().to_bits(),
            root_scale: root_scale.to_bits(),
            color: [
                text_draw.color().r().to_bits(),
                text_draw.color().g().to_bits(),
                text_draw.color().b().to_bits(),
                text_draw.color().a().to_bits(),
            ],
            has_paint,
        }
    }

    #[inline]
    fn matches(
        self,
        text_draw: &TextDraw,
        root_scale: f32,
        paint_slot: u32,
        paints: &[LayerPaint],
    ) -> bool {
        if self.text_hash != text_draw.text_render_hash()
            || self.layout_id != text_draw.layout.id()
            || self.style_hash != text_draw.style_hash
            || self.font_size != text_draw.font_size.to_bits()
            || self.scale != text_draw.scale().to_bits()
            || self.root_scale != root_scale.to_bits()
            || self.color
                != [
                    text_draw.color().r().to_bits(),
                    text_draw.color().g().to_bits(),
                    text_draw.color().b().to_bits(),
                    text_draw.color().a().to_bits(),
                ]
        {
            return false;
        }
        if !self.has_paint {
            *text_draw.layer_paint() == LayerPaint::NONE
        } else {
            paints
                .get(paint_slot as usize)
                .is_some_and(|paint| paint == text_draw.layer_paint())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ExactKey {
    logical: [u32; 4],
    clip: [u32; 4],
    vp_offset: [u32; 2],
    vp_size: [u32; 2],
    transform: [u32; 6],
    flags: u8,
}

impl ExactKey {
    const EMPTY: Self = Self {
        logical: [0; 4],
        clip: [0; 4],
        vp_offset: [0; 2],
        vp_size: [0; 2],
        transform: [0; 6],
        flags: 0,
    };

    #[inline]
    fn of(text_draw: &TextDraw, logical: Rect, viewport: ViewportUniformParams) -> Self {
        let mut flags = u8::from(text_draw.has_snap_anchor()) * FLAG_SNAPPED;
        let clip = match text_draw.clip() {
            Some(clip) => {
                flags |= FLAG_HAS_CLIP;
                [
                    clip.x.to_bits(),
                    clip.y.to_bits(),
                    clip.width.to_bits(),
                    clip.height.to_bits(),
                ]
            }
            None => [0; 4],
        };
        Self {
            logical: [
                logical.x.to_bits(),
                logical.y.to_bits(),
                logical.width.to_bits(),
                logical.height.to_bits(),
            ],
            clip,
            vp_offset: [viewport.offset[0].to_bits(), viewport.offset[1].to_bits()],
            vp_size: [viewport.width, viewport.height],
            transform: viewport.transform.bits(),
            flags,
        }
    }

    #[inline]
    fn matches(self, text_draw: &TextDraw, logical: Rect, viewport: ViewportUniformParams) -> bool {
        if self.logical[0] != logical.x.to_bits()
            || self.logical[1] != logical.y.to_bits()
            || self.logical[2] != logical.width.to_bits()
            || self.logical[3] != logical.height.to_bits()
            || self.vp_offset[0] != viewport.offset[0].to_bits()
            || self.vp_offset[1] != viewport.offset[1].to_bits()
            || self.vp_size[0] != viewport.width
            || self.vp_size[1] != viewport.height
            || self.transform != viewport.transform.bits()
        {
            return false;
        }
        let snapped = (self.flags & FLAG_SNAPPED) != 0;
        if snapped != text_draw.has_snap_anchor() {
            return false;
        }
        let has_clip = (self.flags & FLAG_HAS_CLIP) != 0;
        match text_draw.clip() {
            Some(clip) => {
                has_clip
                    && self.clip
                        == [
                            clip.x.to_bits(),
                            clip.y.to_bits(),
                            clip.width.to_bits(),
                            clip.height.to_bits(),
                        ]
            }
            None => !has_clip,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SlabSpan {
    start: u32,
    len: u32,
    cap: u32,
}

impl SlabSpan {
    fn range(self) -> std::ops::Range<usize> {
        let start = self.start as usize;
        start..start + self.len as usize
    }

    fn write_slice<T: Copy>(&mut self, slab: &mut Vec<T>, src: &[T]) -> bool {
        let Ok(len) = u32::try_from(src.len()) else {
            return false;
        };
        if len <= self.cap {
            let start = self.start as usize;
            slab[start..start + src.len()].copy_from_slice(src);
            self.len = len;
            return true;
        }
        let Ok(start) = u32::try_from(slab.len()) else {
            return false;
        };
        slab.extend_from_slice(src);
        self.start = start;
        self.len = len;
        self.cap = len;
        true
    }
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

struct TextItemEntry {
    content: ContentKey,
    // Reusable slot owned by this entry in `TextItemCache::paints`, kept
    // across transitions to `LayerPaint::NONE` so toggling alpha never leaks.
    paint_slot: u32,
    base_origin: [f32; 2],
    run: SlabSpan,
    run_bounds: [i32; 4],
    exact_key: ExactKey,
    exact: Option<ExactDraw>,
    exact_plain: SlabSpan,
    exact_turned: SlabSpan,
    last_frame: u64,
    state: EntryState,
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
    pub(crate) viewport: ViewportUniformParams,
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
        let entry_peak = usize::try_from(self.entry_peak.value()).unwrap_or(usize::MAX);
        let plain_peak = usize::try_from(self.plain_peak.value()).unwrap_or(usize::MAX);
        let exact_plain_peak = usize::try_from(self.exact_plain_peak.value()).unwrap_or(usize::MAX);
        let exact_turned_peak =
            usize::try_from(self.exact_turned_peak.value()).unwrap_or(usize::MAX);
        if entry_peak == 0 {
            self.clear_and_shrink((0, 0, 0, 0));
            return;
        }
        let entry_trim = trim_len(entry_peak, MIN_ENTRY_TRIM);
        let plain_trim = trim_len(plain_peak, MIN_PLAIN_TRIM);
        let exact_plain_trim = trim_len(exact_plain_peak, MIN_EXACT_TRIM);
        let exact_turned_trim = trim_len(exact_turned_peak, MIN_EXACT_TRIM);
        if self.entries.len() > entry_trim
            || self.paints.len() > entry_trim
            || self.plain.len() > plain_trim
            || self.exact_plain.len() > exact_plain_trim
            || self.exact_turned.len() > exact_turned_trim
        {
            // A list fills up to its trim length again before the next
            // clear, and one frame's stores past it: it keeps that room.
            self.clear_and_shrink((
                entry_trim.saturating_add(entry_peak),
                plain_trim.saturating_add(plain_peak),
                exact_plain_trim.saturating_add(exact_plain_peak),
                exact_turned_trim.saturating_add(exact_turned_peak),
            ));
        }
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
        self.index = IdPages::default();
        self.entries.clear();
        self.plain.clear();
        self.exact_plain.clear();
        self.exact_turned.clear();
        self.paints.clear();
    }

    // Empties the cache; each list gives back what is over twice the room
    // it keeps, the paints the room of the entries.
    #[inline(never)]
    fn clear_and_shrink(
        &mut self,
        (entry_room, plain_room, exact_plain_room, exact_turned_room): (usize, usize, usize, usize),
    ) {
        self.index = IdPages::default();
        self.entries.clear();
        self.plain.clear();
        self.exact_plain.clear();
        self.exact_turned.clear();
        self.paints.clear();
        shrink_past(&mut self.entries, entry_room);
        shrink_past(&mut self.plain, plain_room);
        shrink_past(&mut self.exact_plain, exact_plain_room);
        shrink_past(&mut self.exact_turned, exact_turned_room);
        shrink_past(&mut self.paints, entry_room);
    }

    #[inline]
    pub(crate) fn lookup(
        &mut self,
        text_draw: &TextDraw,
        logical: Rect,
        viewport: ViewportUniformParams,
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
            || self.frame.saturating_sub(entry.last_frame) > TEXT_ITEM_IDLE_FRAMES
            || !entry
                .content
                .matches(text_draw, root_scale, entry.paint_slot, &self.paints)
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

    // The pixels that the run at `slot` covers from its origin, when its last
    // draw put all of it on whole pixels, inside the reach of a text box as
    // high as `logical`. The run lies inside that reach from any whole pixel:
    // of the box, a text's reach takes the corner and the height alone.
    #[inline]
    pub(crate) fn uncut_run_bounds(&self, slot: u32, logical: Rect) -> Option<[i32; 4]> {
        let entry = &self.entries[slot as usize];
        let uncut = matches!(
            entry.exact,
            Some(ExactDraw::WholePlain(
                ExactPlainDraw {
                    alignment: CachedPlainAlignment::Aligned,
                    ..
                },
                _
            ))
        );
        let height = entry.exact_key.logical[3];
        (uncut && height == logical.height.to_bits()).then_some(entry.run_bounds)
    }

    #[inline]
    pub(crate) fn run_instances(&self, slot: u32) -> &[GlyphInstance] {
        let entry = &self.entries[slot as usize];
        &self.plain[entry.run.range()]
    }

    // Shifts the cached run in place to `origin`, appends the shifted instances
    // to `out`, and records `draw` as the entry's latest exact output so a
    // subsequent frame at the same origin hits `Exact` with no shift.
    #[inline]
    pub(crate) fn shift_whole_plain_in_place(
        &mut self,
        slot: u32,
        origin: [f32; 2],
        (text_draw, logical, viewport): (&TextDraw, Rect, ViewportUniformParams),
        draw: ExactPlainDraw,
        out: &mut Vec<GlyphInstance>,
    ) {
        let entry = &mut self.entries[slot as usize];
        let range = entry.run.range();
        let moved = [
            origin[0] - entry.base_origin[0],
            origin[1] - entry.base_origin[1],
        ];
        out.extend(self.plain[range].iter().map(|glyph| glyph.moved(moved)));
        entry.exact_key = ExactKey::of(text_draw, logical, viewport);
        entry.exact = Some(ExactDraw::WholePlain(draw, moved));
    }

    #[inline]
    pub(crate) fn remember_exact_empty(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, ViewportUniformParams),
    ) {
        if let Some(entry) = self.entries.get_mut(slot as usize) {
            entry.exact_key = ExactKey::of(text_draw, logical, viewport);
            entry.exact = Some(ExactDraw::Empty);
        }
    }

    #[inline]
    pub(crate) fn remember_exact_plain(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, ViewportUniformParams),
        draw: ExactPlainDraw,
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
            entry.exact = Some(ExactDraw::ClippedPlain(draw));
            if entry.exact_plain.len > old_len {
                self.seen_exact_plain += u64::from(entry.exact_plain.len - old_len);
            }
        }
    }

    #[inline]
    pub(crate) fn remember_exact_turned(
        &mut self,
        slot: u32,
        (text_draw, logical, viewport): (&TextDraw, Rect, ViewportUniformParams),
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
            entry.exact = Some(ExactDraw::Turned { scissor });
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

    // Stores the run `quads` as `item`, whose draw at its present place `exact`
    // tells. `None` when the cache takes no such text: a tail lies there still.
    #[inline(never)]
    pub(crate) fn store(
        &mut self,
        item: &StoreTextItem<'_>,
        quads: RunQuads<'_>,
        exact: Option<ExactPlainDraw>,
    ) -> Option<u32> {
        if self.suppress_stores {
            return None;
        }
        if item.base_origin[0].abs() >= MAX_EXACT_ORIGIN
            || item.base_origin[1].abs() >= MAX_EXACT_ORIGIN
        {
            return None;
        }
        let (stored, len) = match quads {
            RunQuads::Listed(quads) => (self.plain.len(), quads.len()),
            RunQuads::Tail(start) => (start, self.plain.len() - start),
        };
        let run_len = u32::try_from(len).ok()?;
        let exact = match exact {
            Some(draw) => Some(ExactDraw::WholePlain(draw, [0.0; 2])),
            None if len == 0 => Some(ExactDraw::Empty),
            None => None,
        };
        let node_id: NodeId = item.text_draw.node_id;
        if node_id.0 >= MAX_INDEXED_NODE_ID {
            return None;
        }
        let existing = self
            .index
            .entry(node_id.0)
            .copied()
            .filter(|slot| !slot.is_vacant());
        let same_content = existing.is_some_and(|slot| {
            let entry = &self.entries[slot.0 as usize];
            entry.content.matches(
                item.text_draw,
                item.root_scale,
                entry.paint_slot,
                &self.paints,
            )
        });
        let (paint_slot, has_paint) = self.store_paint(
            item.text_draw.layer_paint(),
            existing.map_or(NO_PAINT, |slot| self.entries[slot.0 as usize].paint_slot),
        );
        let content = ContentKey::of(item.text_draw, item.root_scale, has_paint);
        let exact_key = if exact.is_some() {
            ExactKey::of(item.text_draw, item.logical, item.viewport)
        } else {
            ExactKey::EMPTY
        };
        let described = (content, paint_slot, exact_key, exact, item);
        let run = (quads, stored, run_len);
        match existing {
            Some(slot) => self
                .update_entry(slot.0 as usize, same_content, described, run)
                .then_some(slot.0),
            None => self.add_entry(described, run),
        }
    }

    #[inline]
    fn add_entry(
        &mut self,
        (content, paint_slot, exact_key, exact, item): (
            ContentKey,
            u32,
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
            content,
            paint_slot,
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
        (content, paint_slot, exact_key, exact, item): (
            ContentKey,
            u32,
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
            entry.paint_slot = paint_slot;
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
        entry.paint_slot = paint_slot;
        entry.base_origin = item.base_origin;
        entry.run.len = run_len;
        entry.run_bounds = item.run_bounds;
        entry.exact_plain.len = 0;
        entry.exact_turned.len = 0;
        entry.exact_key = exact_key;
        entry.exact = exact;
        true
    }

    // Stores `paint` in `existing_slot` when the entry already owns one,
    // preserving `existing_slot` even when `paint` returns to `LayerPaint::NONE`.
    fn store_paint(&mut self, paint: &LayerPaint, existing_slot: u32) -> (u32, bool) {
        if *paint == LayerPaint::NONE {
            return (existing_slot, false);
        }
        if existing_slot != NO_PAINT
            && let Some(kept) = self.paints.get_mut(existing_slot as usize)
        {
            kept.clone_from(paint);
            return (existing_slot, true);
        }
        let Ok(slot) = u32::try_from(self.paints.len()) else {
            return (existing_slot, false);
        };
        self.paints.push(paint.clone());
        (slot, true)
    }
}

// The length past which a list's stale items clear the cache: twice what
// the busiest recent frame drew from it, and `min` at least.
fn trim_len(peak: usize, min: usize) -> usize {
    peak.saturating_mul(2).max(min)
}

// Gives back the room of the emptied `list` past `room` once it keeps more
// than twice that.
fn shrink_past<T>(list: &mut Vec<T>, room: usize) {
    if list.capacity() > room.saturating_mul(2) {
        list.shrink_to(room);
    }
}
