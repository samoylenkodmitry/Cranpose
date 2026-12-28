// Producer-side retained chunk identity keys, live catalog mirror, and
// `ShownChunks` validity tracking across full repaints and resizes.

use cranpose_core::{RecordRef, StoreId, collections::map::HashMap};
use cranpose_render_common::scene_store::{BLUR_PIXEL_SLACK, RecordChanges, SceneUpdate};
use cranpose_ui_graphics::{Point, Rect};

use crate::{render::TargetRect, scene::SnapAnchor, target_state::TargetSetting};

// 128-bit fingerprint of a flat retainable sibling span, its walk context,
// and the exact revision and placement of every member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RetainedChunkKey {
    hi: u64,
    lo: u64,
    count: u32,
    first: RecordRef,
}

pub(crate) struct RetainedKeyBuilder {
    hi: u64,
    lo: u64,
    count: u32,
    first: Option<RecordRef>,
}

impl RetainedKeyBuilder {
    pub(crate) fn new(
        store_id: StoreId,
        root_scale: f32,
        offset: Point,
        visual_clip: Option<Rect>,
        snap_anchor: Option<SnapAnchor>,
        parent_content_offset: Point,
        translated: u8,
    ) -> Self {
        let mut builder = Self {
            hi: 0xcbf2_9ce4_8422_2325,
            lo: 0x9e37_79b9_7f4a_7c15,
            count: 0,
            first: None,
        };
        builder.mix_hash(store_id);
        builder.mix_u64(u64::from(root_scale.to_bits()));
        builder.mix_pair(offset.x.to_bits(), offset.y.to_bits());
        builder.mix_pair(
            parent_content_offset.x.to_bits(),
            parent_content_offset.y.to_bits(),
        );
        builder.mix_u64(u64::from(translated));
        match visual_clip {
            Some(clip) => {
                builder.mix_u64(1);
                builder.mix_pair(clip.x.to_bits(), clip.y.to_bits());
                builder.mix_pair(clip.width.to_bits(), clip.height.to_bits());
            }
            None => builder.mix_u64(0),
        }
        match snap_anchor {
            Some(anchor) => {
                builder.mix_u64(1);
                builder.mix_pair(anchor.origin.x.to_bits(), anchor.origin.y.to_bits());
                builder.mix_u64(u64::from(anchor.device_pixel_step.to_bits()));
            }
            None => builder.mix_u64(0),
        }
        builder
    }

    #[inline]
    pub(crate) fn push_member(
        &mut self,
        changes: RecordChanges,
        origin: Point,
        content_offset: Point,
        kind_tag: u8,
    ) {
        if self.first.is_none() {
            self.first = Some(changes.record());
        }
        self.count = self.count.saturating_add(1);
        self.mix_hash(changes);
        self.mix_pair(origin.x.to_bits(), origin.y.to_bits());
        self.mix_pair(content_offset.x.to_bits(), content_offset.y.to_bits());
        self.mix_u64(u64::from(kind_tag));
    }

    pub(crate) fn for_moving_layer(
        store_id: StoreId,
        root_scale: f32,
        record: RecordRef,
        subtree: SceneUpdate,
        content_offset: Point,
        translated: u8,
    ) -> RetainedChunkKey {
        let mut builder =
            Self::new_moving(store_id, root_scale, record, content_offset, translated);
        builder.mix_hash(subtree);
        builder.count = 1;
        builder.finish().expect("moving layer key has first record")
    }

    pub(crate) fn new_moving(
        store_id: StoreId,
        root_scale: f32,
        first: RecordRef,
        content_offset: Point,
        translated: u8,
    ) -> Self {
        let mut builder = Self {
            hi: 0x517c_c1b7_2722_0a95,
            lo: 0x94d0_49bb_1331_11eb,
            count: 0,
            first: Some(first),
        };
        builder.mix_hash(store_id);
        builder.mix_u64(u64::from(root_scale.to_bits()));
        builder.mix_hash(first);
        builder.mix_pair(content_offset.x.to_bits(), content_offset.y.to_bits());
        builder.mix_u64(u64::from(translated));
        builder
    }

    #[inline]
    pub(crate) fn push_moving_child(
        &mut self,
        record: RecordRef,
        subtree: SceneUpdate,
        origin: Point,
        content_offset: Point,
        kind_tag: u8,
    ) {
        self.count = self.count.saturating_add(1);
        self.mix_hash(record);
        self.mix_hash(subtree);
        self.mix_pair(origin.x.to_bits(), origin.y.to_bits());
        self.mix_pair(content_offset.x.to_bits(), content_offset.y.to_bits());
        self.mix_u64(u64::from(kind_tag));
    }

    pub(crate) fn finish(self) -> Option<RetainedChunkKey> {
        let first = self.first?;
        Some(RetainedChunkKey {
            hi: splitmix64(self.hi ^ u64::from(self.count)),
            lo: splitmix64(self.lo ^ (u64::from(self.count) << 32)),
            count: self.count,
            first,
        })
    }

    #[inline]
    fn mix_pair(&mut self, a: u32, b: u32) {
        self.mix_u64((u64::from(a) << 32) | u64::from(b));
    }

    #[inline]
    fn mix_u64(&mut self, value: u64) {
        self.hi = (self.hi ^ value).wrapping_mul(0x0000_0100_0000_01b3);
        self.lo = splitmix64(self.lo ^ value.rotate_left(17));
    }

    #[inline]
    fn mix_hash<T: std::hash::Hash>(&mut self, value: T) {
        let mut h1 = PairHasher(self.hi, 0x0000_0100_0000_01b3);
        value.hash(&mut h1);
        self.hi = h1.0;
        let mut h2 = PairHasher(self.lo, 0x94d0_49bb_1331_11eb);
        value.hash(&mut h2);
        self.lo = h2.0;
    }
}

struct PairHasher(u64, u64);

impl std::hash::Hasher for PairHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(self.1);
        }
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(self.1);
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.0 = (self.0 ^ u64::from(value)).wrapping_mul(self.1);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

// A flat retainable sibling span already resident on the GPU.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetainedChunkRef {
    pub(crate) key: RetainedChunkKey,
    pub(crate) bounds: Rect,
    pub(crate) has_occluders: bool,
    pub(crate) depth_span: u32,
    pub(crate) item_count: u32,
    pub(crate) replay_origin_px: [f32; 2],
    pub(crate) replay_clip: Option<TargetRect>,
}

// A flat retainable sibling span collected normally into `draw_ops[op_start..op_end]`
// after a cache miss, so `encode_pass` can compile and cache it in place.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetainedSpan {
    pub(crate) key: RetainedChunkKey,
    pub(crate) op_start: usize,
    pub(crate) op_end: usize,
    pub(crate) first_record: RecordRef,
    pub(crate) compiled_origin_px: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RetainedChunkMeta {
    pub(crate) has_occluders: bool,
    pub(crate) depth_span: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RetainedCatalogEntry {
    pub(crate) key: RetainedChunkKey,
    pub(crate) has_occluders: bool,
    pub(crate) depth_span: u32,
}

// Live GPU retained chunk catalog sent back to the producer only when it changes.
#[derive(Clone, Debug, Default)]
pub(crate) struct RetainedCatalogUpdate {
    pub(crate) entries: Vec<RetainedCatalogEntry>,
}

// Producer-side mirror of the GPU retained chunk keys currently resident.
#[derive(Default)]
pub(crate) struct RetainedCatalog {
    entries: HashMap<RetainedChunkKey, RetainedChunkMeta>,
}

impl RetainedCatalog {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn apply(&mut self, update: RetainedCatalogUpdate) {
        self.entries.clear();
        self.entries.reserve(update.entries.len());
        for entry in update.entries {
            self.entries.insert(
                entry.key,
                RetainedChunkMeta {
                    has_occluders: entry.has_occluders,
                    depth_span: entry.depth_span,
                },
            );
        }
    }

    #[inline]
    pub(crate) fn lookup(&self, key: RetainedChunkKey) -> Option<RetainedChunkMeta> {
        self.entries.get(&key).copied()
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<(RetainedChunkKey, RetainedChunkMeta)>()
    }
}

// Whether `ShownChunks` keeps or discards its recorded entries at frame start.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShownReset {
    Keep,
    Clear,
}

// Whether the completed walk recorded `ShownRecord`s.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShownRecorded {
    Yes,
    No,
}

// Tracks which retained chunks currently have exact `TargetState::shown`
// entries in `TargetState::shown`, and the `(viewport, root_scale)` they were
// recorded at, so resizes keep valid `Shown` entries without re-walking them.
const SHOWN_CHUNK_MASK_WORDS: usize = 8;

pub(crate) type ShownChunkMask = [u64; SHOWN_CHUNK_MASK_WORDS];

#[derive(Default)]
pub(crate) struct ShownChunks {
    setting: Option<((u32, u32), f32)>,
    slot_mask: ShownChunkMask,
    chunks: HashMap<RecordRef, RetainedChunkKey>,
}

impl ShownChunks {
    #[inline]
    fn slot_bit(record: RecordRef) -> (usize, u64) {
        let index = record.id.index();
        (
            (index >> 6) & (SHOWN_CHUNK_MASK_WORDS - 1),
            1u64 << (index & 63),
        )
    }

    #[inline]
    pub(crate) fn slot_mask(&self) -> &ShownChunkMask {
        &self.slot_mask
    }

    #[inline]
    pub(crate) fn mask_may_hold(mask: &ShownChunkMask, record: RecordRef) -> bool {
        let (word, bit) = Self::slot_bit(record);
        (mask[word] & bit) != 0
    }

    #[inline]
    fn may_hold(&self, record: RecordRef) -> bool {
        Self::mask_may_hold(&self.slot_mask, record)
    }

    pub(crate) fn begin(
        &mut self,
        prev: Option<TargetSetting>,
        next: TargetSetting,
        reset: ShownReset,
    ) {
        if reset == ShownReset::Clear {
            self.clear();
            return;
        }
        let Some(prev) = prev else {
            self.clear();
            return;
        };
        if prev.root_scale.to_bits() != next.root_scale.to_bits() {
            self.clear();
        }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    #[inline]
    pub(crate) fn remove(&mut self, record: RecordRef) {
        if self.may_hold(record) {
            self.remove_present(record);
        }
    }

    pub(crate) fn remove_written(&mut self, shown: &[crate::collect::ShownRecord]) {
        for record in shown {
            if self.may_hold(record.record) {
                self.remove_present(record.record);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn remove_present(&mut self, record: RecordRef) {
        self.chunks.remove(&record);
        if self.chunks.is_empty() {
            self.slot_mask = [0; SHOWN_CHUNK_MASK_WORDS];
        }
    }

    pub(crate) fn finish(
        &mut self,
        spans: &[RetainedSpan],
        setting: TargetSetting,
        recorded: ShownRecorded,
    ) {
        if recorded == ShownRecorded::Yes {
            for span in spans {
                if span.compiled_origin_px.is_some() {
                    continue;
                }
                let (word, bit) = Self::slot_bit(span.first_record);
                self.slot_mask[word] |= bit;
                self.chunks.insert(span.first_record, span.key);
            }
        }
        self.setting = Some((setting.viewport, setting.root_scale));
    }

    pub(crate) fn clear(&mut self) {
        self.setting = None;
        self.slot_mask = [0; SHOWN_CHUNK_MASK_WORDS];
        self.chunks.clear();
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.chunks.capacity() * size_of::<(RecordRef, RetainedChunkKey)>()
    }

    pub(crate) fn valid_for(
        &self,
        first: RecordRef,
        key: RetainedChunkKey,
        bounds: Rect,
        setting: TargetSetting,
    ) -> bool {
        if !self.may_hold(first) || self.chunks.get(&first) != Some(&key) {
            return false;
        }
        let Some((old_vp, old_scale)) = self.setting else {
            return false;
        };
        if old_scale.to_bits() != setting.root_scale.to_bits() {
            return false;
        }
        let margin = 2.0 + BLUR_PIXEL_SLACK * (1.0 - old_scale).max(0.0);
        if old_vp.0 != setting.viewport.0
            && (bounds.x + bounds.width) * old_scale + margin
                > old_vp.0.min(setting.viewport.0) as f32
        {
            return false;
        }
        if old_vp.1 != setting.viewport.1
            && (bounds.y + bounds.height) * old_scale + margin
                > old_vp.1.min(setting.viewport.1) as f32
        {
            return false;
        }
        true
    }
}
