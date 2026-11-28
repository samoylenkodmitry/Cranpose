use cranpose_core::{
    NodeId,
    collections::id_pages::{IdPages, Vacant},
};
use cranpose_render_common::layer_paint::LayerPaint;
use cranpose_ui_graphics::Rect;

use crate::{
    idle_pool::RecentPeak,
    render::{GlyphInstance, TargetRect, ViewportUniformParams},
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
// Sentinel or synthetic ids far above real node ranges skip the radix table so
// `IdPages`'s directory vector stays small.
const MAX_INDEXED_NODE_ID: usize = 1 << 22;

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

#[derive(Clone, Copy)]
pub(crate) struct ExactPlainDraw {
    pub(crate) alignment: CachedPlainAlignment,
    pub(crate) scissor: Option<TargetRect>,
    pub(crate) bounds: TargetRect,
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
    paint: u32,
}

impl ContentKey {
    fn of(text_draw: &TextDraw, root_scale: f32, paint: u32) -> Self {
        Self {
            text_hash: text_draw.text.render_hash(),
            style_hash: text_draw.style_hash,
            layout_id: text_draw.layout.id(),
            font_size: text_draw.font_size.to_bits(),
            scale: text_draw.scale.to_bits(),
            root_scale: root_scale.to_bits(),
            color: [
                text_draw.color.r().to_bits(),
                text_draw.color.g().to_bits(),
                text_draw.color.b().to_bits(),
                text_draw.color.a().to_bits(),
            ],
            paint,
        }
    }

    #[inline]
    fn matches(self, text_draw: &TextDraw, root_scale: f32, paints: &[LayerPaint]) -> bool {
        if self.text_hash != text_draw.text.render_hash()
            || self.layout_id != text_draw.layout.id()
            || self.style_hash != text_draw.style_hash
            || self.font_size != text_draw.font_size.to_bits()
            || self.scale != text_draw.scale.to_bits()
            || self.root_scale != root_scale.to_bits()
            || self.color
                != [
                    text_draw.color.r().to_bits(),
                    text_draw.color.g().to_bits(),
                    text_draw.color.b().to_bits(),
                    text_draw.color.a().to_bits(),
                ]
        {
            return false;
        }
        if self.paint == NO_PAINT {
            text_draw.layer_paint == LayerPaint::NONE
        } else {
            paints
                .get(self.paint as usize)
                .is_some_and(|paint| *paint == text_draw.layer_paint)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ExactKey {
    logical: [u32; 4],
    clip: [u32; 4],
    vp_offset: [u32; 2],
    vp_size: [u32; 2],
    flags: u8,
}

impl ExactKey {
    const EMPTY: Self = Self {
        logical: [0; 4],
        clip: [0; 4],
        vp_offset: [0; 2],
        vp_size: [0; 2],
        flags: 0,
    };

    #[inline]
    fn of(text_draw: &TextDraw, logical: Rect, viewport: ViewportUniformParams) -> Self {
        let mut flags = u8::from(text_draw.snap_anchor.is_some()) * FLAG_SNAPPED;
        let clip = match text_draw.clip {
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
        {
            return false;
        }
        let snapped = (self.flags & FLAG_SNAPPED) != 0;
        if snapped != text_draw.snap_anchor.is_some() {
            return false;
        }
        let has_clip = (self.flags & FLAG_HAS_CLIP) != 0;
        match text_draw.clip {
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

struct TextItemEntry {
    content: ContentKey,
    base_origin: [f32; 2],
    run_start: u32,
    run_len: u32,
    run_cap: u32,
    run_bounds: [i32; 4],
    exact_key: ExactKey,
    exact: Option<ExactPlainDraw>,
    last_frame: u64,
}

pub(crate) struct CachedTextRun<'a> {
    pub(crate) slot: u32,
    pub(crate) base_origin: [f32; 2],
    pub(crate) run_bounds: [i32; 4],
    pub(crate) instances: &'a [GlyphInstance],
}

pub(crate) enum TextItemHit<'a> {
    Exact {
        instances: &'a [GlyphInstance],
        draw: ExactPlainDraw,
    },
    Content(CachedTextRun<'a>),
    Miss,
}

enum WriteTarget<'a> {
    Overwrite(&'a mut [GlyphInstance]),
    Append(&'a mut Vec<GlyphInstance>),
}

pub(crate) struct StoreTextItem<'a> {
    pub(crate) text_draw: &'a TextDraw,
    pub(crate) logical: Rect,
    pub(crate) viewport: ViewportUniformParams,
    pub(crate) root_scale: f32,
    pub(crate) base_origin: [f32; 2],
    pub(crate) run_bounds: [i32; 4],
    pub(crate) exact: Option<ExactPlainDraw>,
}

// Per-node cache of pre-built glyph instances and exact shared draw commands.
// Indexed densely by `NodeId` through `IdPages` into a compact `entries` table;
// keeps one flat instance slab with in-place overwrite for same-length updates
// and resets whenever its size passes twice the recent frame peak.
#[derive(Default)]
pub(crate) struct TextItemCache {
    index: IdPages<EntryIndex, 128, 128>,
    entries: Vec<TextItemEntry>,
    plain: Vec<GlyphInstance>,
    paints: Vec<LayerPaint>,
    atlas_generation: u64,
    frame: u64,
    seen_entries: u64,
    seen_instances: u64,
    entry_peak: RecentPeak,
    plain_peak: RecentPeak,
}

impl TextItemCache {
    pub(crate) fn begin_frame(&mut self, atlas_generation: u64) {
        self.frame = self.frame.wrapping_add(1);
        self.entry_peak.reach(self.seen_entries);
        self.plain_peak.reach(self.seen_instances);
        self.seen_entries = 0;
        self.seen_instances = 0;
        self.entry_peak.end_frame();
        self.plain_peak.end_frame();
        if self.atlas_generation != atlas_generation {
            self.reset_for_atlas(atlas_generation);
            return;
        }
        if self.entries.is_empty() {
            return;
        }
        let entry_peak = usize::try_from(self.entry_peak.value()).unwrap_or(usize::MAX);
        let plain_peak = usize::try_from(self.plain_peak.value()).unwrap_or(usize::MAX);
        if entry_peak == 0 {
            self.clear_and_shrink(0, 0);
            return;
        }
        if self.entries.len() > entry_peak.saturating_mul(2).max(MIN_ENTRY_TRIM)
            || self.plain.len() > plain_peak.saturating_mul(2).max(MIN_PLAIN_TRIM)
        {
            self.clear_and_shrink(entry_peak, plain_peak);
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
        self.paints.clear();
    }

    #[inline(never)]
    fn clear_and_shrink(&mut self, entry_peak: usize, plain_peak: usize) {
        self.index = IdPages::default();
        self.entries.clear();
        self.plain.clear();
        self.paints.clear();
        if self.entries.capacity() > entry_peak.saturating_mul(2) {
            self.entries.shrink_to(entry_peak);
        }
        if self.plain.capacity() > plain_peak.saturating_mul(2) {
            self.plain.shrink_to(plain_peak);
        }
        if self.paints.capacity() > 64 {
            self.paints.shrink_to(0);
        }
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
        let slot_index = slot.0 as usize;
        let entry = &mut self.entries[slot_index];
        if !entry.content.matches(text_draw, root_scale, &self.paints) {
            return TextItemHit::Miss;
        }
        if entry.last_frame != self.frame {
            entry.last_frame = self.frame;
            self.seen_entries += 1;
            self.seen_instances += u64::from(entry.run_len);
        }
        let start = entry.run_start as usize;
        let end = start + entry.run_len as usize;
        let instances = &self.plain[start..end];
        if let Some(draw) = entry.exact
            && viewport.transform.is_identity()
            && entry.exact_key.matches(text_draw, logical, viewport)
        {
            return TextItemHit::Exact { instances, draw };
        }
        TextItemHit::Content(CachedTextRun {
            slot: slot.0,
            base_origin: entry.base_origin,
            run_bounds: entry.run_bounds,
            instances,
        })
    }

    #[inline]
    pub(crate) fn remember_exact(
        &mut self,
        slot: u32,
        text_draw: &TextDraw,
        logical: Rect,
        viewport: ViewportUniformParams,
        draw: ExactPlainDraw,
    ) {
        if let Some(entry) = self.entries.get_mut(slot as usize) {
            entry.exact_key = ExactKey::of(text_draw, logical, viewport);
            entry.exact = Some(draw);
        }
    }

    #[inline(never)]
    pub(crate) fn store_slice(&mut self, item: &StoreTextItem<'_>, instances: &[GlyphInstance]) {
        self.store_with(item, instances.len(), |target| match target {
            WriteTarget::Overwrite(dst) => dst.copy_from_slice(instances),
            WriteTarget::Append(dst) => dst.extend_from_slice(instances),
        });
    }

    #[inline(never)]
    pub(crate) fn store_iter(
        &mut self,
        item: &StoreTextItem<'_>,
        len: usize,
        instances: impl Iterator<Item = GlyphInstance>,
    ) {
        self.store_with(item, len, |target| match target {
            WriteTarget::Overwrite(dst) => {
                for (slot, glyph) in dst.iter_mut().zip(instances) {
                    *slot = glyph;
                }
            }
            WriteTarget::Append(dst) => dst.extend(instances),
        });
    }

    fn store_with(
        &mut self,
        item: &StoreTextItem<'_>,
        len: usize,
        write: impl FnOnce(WriteTarget<'_>),
    ) {
        if item.base_origin[0].abs() >= MAX_EXACT_ORIGIN
            || item.base_origin[1].abs() >= MAX_EXACT_ORIGIN
        {
            return;
        }
        let Ok(run_len) = u32::try_from(len) else {
            return;
        };
        let node_id: NodeId = item.text_draw.node_id;
        if node_id.0 >= MAX_INDEXED_NODE_ID {
            return;
        }
        let existing = self
            .index
            .entry(node_id.0)
            .copied()
            .filter(|slot| !slot.is_vacant());
        let paint = self.store_paint(
            &item.text_draw.layer_paint,
            existing.map(|slot| self.entries[slot.0 as usize].content.paint),
        );
        let content = ContentKey::of(item.text_draw, item.root_scale, paint);
        let exact_key = if item.exact.is_some() {
            ExactKey::of(item.text_draw, item.logical, item.viewport)
        } else {
            ExactKey::EMPTY
        };
        if let Some(slot) = existing {
            self.update_entry(slot.0 as usize, (content, exact_key, item, run_len), write);
            return;
        }
        let Ok(entry_index) = u32::try_from(self.entries.len()) else {
            return;
        };
        let Ok(run_start) = u32::try_from(self.plain.len()) else {
            return;
        };
        write(WriteTarget::Append(&mut self.plain));
        self.entries.push(TextItemEntry {
            content,
            base_origin: item.base_origin,
            run_start,
            run_len,
            run_cap: run_len,
            run_bounds: item.run_bounds,
            exact_key,
            exact: item.exact,
            last_frame: self.frame,
        });
        self.index.update(node_id.0, |slot| {
            *slot = EntryIndex(entry_index);
        });
        self.seen_entries += 1;
        self.seen_instances += u64::from(run_len);
    }

    fn update_entry(
        &mut self,
        slot_index: usize,
        (content, exact_key, item, run_len): (ContentKey, ExactKey, &StoreTextItem<'_>, u32),
        write: impl FnOnce(WriteTarget<'_>),
    ) {
        let entry = &mut self.entries[slot_index];
        if entry.last_frame != self.frame {
            entry.last_frame = self.frame;
            self.seen_entries += 1;
            self.seen_instances += u64::from(run_len);
        }
        if run_len <= entry.run_cap {
            let start = entry.run_start as usize;
            let len = run_len as usize;
            write(WriteTarget::Overwrite(&mut self.plain[start..start + len]));
        } else {
            let Ok(run_start) = u32::try_from(self.plain.len()) else {
                return;
            };
            write(WriteTarget::Append(&mut self.plain));
            entry.run_start = run_start;
            entry.run_cap = run_len;
        }
        entry.content = content;
        entry.base_origin = item.base_origin;
        entry.run_len = run_len;
        entry.run_bounds = item.run_bounds;
        entry.exact_key = exact_key;
        entry.exact = item.exact;
    }

    fn store_paint(&mut self, paint: &LayerPaint, existing: Option<u32>) -> u32 {
        if *paint == LayerPaint::NONE {
            return NO_PAINT;
        }
        if let Some(slot) = existing
            && slot != NO_PAINT
            && let Some(kept) = self.paints.get_mut(slot as usize)
        {
            kept.clone_from(paint);
            return slot;
        }
        let Ok(slot) = u32::try_from(self.paints.len()) else {
            return NO_PAINT;
        };
        self.paints.push(paint.clone());
        slot
    }
}
