use std::rc::Rc;

use cranpose_core::{
    NodeId,
    collections::{bounded_lru::BoundedLruCache, map::HashMap},
};
use cranpose_render_common::raster_cache::LayerRasterCacheKey;

use crate::{
    draw_pass::ResolvedCompositeKind,
    fill_budget::FillBudget,
    frame::DeviceRect,
    frame_graph::FrameTextureDescriptor,
    geometry::offscreen_byte_size,
    gpu_memory_budget::GpuMemoryBudget,
    idle_pool::IDLE_FRAMES,
    kept_pixels::{KeptPixels, KeptSurface},
    offscreen::OffscreenTarget,
    paintings::Paintings,
    pending_pipelines::{DeferredFills, RetainedPixels},
};

const MAX_ENTRIES: usize = 4096;
const CONSTRAINED_IDLE_FRAMES: u64 = 4;

#[derive(Clone, Copy)]
pub(crate) enum LayerRemoval {
    Pool,
    DropSharedAtlas,
}

#[derive(Clone)]
pub(crate) enum RetainedContent {
    Surface,
    Composite(ResolvedCompositeKind),
}

#[derive(Clone)]
pub(crate) struct Retained {
    pub(crate) texture: Rc<OffscreenTarget>,
    /// The part of the texture the entry holds: all of it when none, a
    /// member's place when the texture is an atlas other entries share.
    pub(crate) region: Option<DeviceRect>,
    pub(crate) content: RetainedContent,
    // Pending pipelines whose stand-ins these pixels may show; dropped once
    // those pipelines land.
    pub(crate) pixels: RetainedPixels,
}

impl Retained {
    pub(crate) fn surface(texture: Rc<OffscreenTarget>, pixels: RetainedPixels) -> Self {
        Self {
            texture,
            region: None,
            content: RetainedContent::Surface,
            pixels,
        }
    }

    /// The surface at `region` of an atlas.
    pub(crate) fn surface_in(
        texture: Rc<OffscreenTarget>,
        region: DeviceRect,
        pixels: RetainedPixels,
    ) -> Self {
        Self {
            texture,
            region: Some(region),
            content: RetainedContent::Surface,
            pixels,
        }
    }

    pub(crate) fn composite(
        texture: Rc<OffscreenTarget>,
        kind: ResolvedCompositeKind,
        pixels: RetainedPixels,
    ) -> Self {
        Self {
            texture,
            region: None,
            content: RetainedContent::Composite(kind),
            pixels,
        }
    }

    /// The pixels the entry holds.
    pub(crate) fn area(&self) -> u64 {
        match self.region {
            Some(region) => (region.width * region.height) as u64,
            None => u64::from(self.texture.width) * u64::from(self.texture.height),
        }
    }

    pub(crate) fn kept_surface(&self) -> KeptSurface {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "retained atlas regions hold non-negative pixel origins and extents"
        )]
        let (origin, size) = match self.region {
            Some(region) => (
                [region.x as u32, region.y as u32],
                [region.width as u32, region.height as u32],
            ),
            None => ([0, 0], [self.texture.width, self.texture.height]),
        };
        KeptSurface {
            target: Rc::clone(&self.texture),
            origin,
            size,
        }
    }
}

struct Allocation {
    bytes: u64,
    holders: usize,
    transient: Option<FrameTextureDescriptor>,
    /// The pixels the texture's holders hold, and the most they held.
    held: u64,
    peak: u64,
}

#[derive(Default)]
struct AllocationLedger {
    records: HashMap<usize, Allocation>,
    bytes: u64,
}

impl AllocationLedger {
    fn attach(
        &mut self,
        id: usize,
        bytes: u64,
        transient: Option<FrameTextureDescriptor>,
        held: u64,
    ) {
        let record = self.records.entry(id).or_insert(Allocation {
            bytes,
            holders: 0,
            transient,
            held: 0,
            peak: 0,
        });
        record.holders += 1;
        record.held += held;
        record.peak = record.peak.max(record.held);
        if record.holders == 1 {
            self.bytes = self.bytes.saturating_add(record.bytes);
        }
    }

    fn detach(&mut self, id: usize, held: u64) -> Option<Allocation> {
        let record = self.records.get_mut(&id)?;
        record.holders -= 1;
        record.held = record.held.saturating_sub(held);
        if record.holders > 0 {
            return None;
        }
        let record = self.records.remove(&id)?;
        self.bytes = self.bytes.saturating_sub(record.bytes);
        Some(record)
    }

    /// Whether the texture's holders keep under a quarter of the pixels
    /// they once held: an atlas whose members mostly left.
    fn sparse(&self, id: usize) -> bool {
        self.records
            .get(&id)
            .is_some_and(|record| record.held.saturating_mul(4) < record.peak)
    }
}

fn texture_id(texture: &Rc<OffscreenTarget>) -> usize {
    Rc::as_ptr(texture) as usize
}

struct Entry {
    retained: Retained,
    used: u64,
}

pub(crate) struct LayerCache {
    entries: BoundedLruCache<LayerRasterCacheKey, Entry>,
    ledger: AllocationLedger,
    retired: Vec<(Option<FrameTextureDescriptor>, Rc<OffscreenTarget>)>,
    /// Shared textures whose holders mostly left: their last entries go
    /// at the frame's end, so the texture goes back to its pool.
    sparse: Vec<usize>,
    shared_budget: GpuMemoryBudget,
    max_bytes: u64,
    // The bytes idle rasters stay within: one no frame read for
    // `idle_frames` leaves only while the cache holds more.
    idle_floor: u64,
    idle_frames: u64,
    frame: u64,
    // Reads of entries that may hold a stand-in: a layer drawn from one
    // holds it too.
    interim_reads: u64,
    interim_entries: usize,
    node_keyed_entries: usize,
    evict_scratch: Vec<LayerRasterCacheKey>,
    pub(crate) fills: FillBudget,
    pub(crate) disk: KeptPixels,
    pub(crate) paintings: Paintings,
}

impl LayerCache {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_budget_and_disk(GpuMemoryBudget::default().bytes(), KeptPixels::load())
    }

    pub(crate) fn for_device(
        device: &wgpu::Device,
        composition_format: wgpu::TextureFormat,
        backend: wgpu::Backend,
    ) -> Self {
        Self::with_budget_and_disk(
            GpuMemoryBudget::default().bytes(),
            KeptPixels::load_for_device(device, composition_format, backend),
        )
    }

    #[cfg(test)]
    fn with_budget(max_bytes: u64) -> Self {
        Self::with_budget_and_disk(max_bytes, KeptPixels::load())
    }

    fn with_budget_and_disk(max_bytes: u64, disk: KeptPixels) -> Self {
        Self {
            entries: BoundedLruCache::with_capacity_at_least_one(MAX_ENTRIES),
            ledger: AllocationLedger::default(),
            retired: Vec::new(),
            sparse: Vec::new(),
            shared_budget: GpuMemoryBudget::new(max_bytes),
            max_bytes,
            idle_floor: 0,
            idle_frames: IDLE_FRAMES,
            frame: 0,
            interim_reads: 0,
            interim_entries: 0,
            node_keyed_entries: 0,
            evict_scratch: Vec::new(),
            fills: FillBudget::default(),
            disk,
            paintings: Paintings::default(),
        }
    }

    #[inline]
    pub(crate) fn contains(&self, key: &LayerRasterCacheKey) -> bool {
        self.entries.peek(key).is_some()
    }

    pub(crate) fn get(&mut self, key: &LayerRasterCacheKey) -> Option<&Retained> {
        let frame = self.frame;
        let (is_interim, surface) = {
            let entry = self.entries.get_mut(key)?;
            entry.used = frame;
            (
                entry.retained.pixels.is_interim(),
                entry.retained.kept_surface(),
            )
        };
        if is_interim {
            self.interim_reads += 1;
        }
        let entries = &self.entries;
        self.disk.shown(key, surface, |inside| {
            entries
                .peek(inside)
                .map(|entry| entry.retained.kept_surface())
        });
        // `get_mut` above promoted `key` to newest, so `iter().next()` borrows
        // its entry in O(1) without cloning `Retained` or hashing a second time.
        self.entries.iter().next().map(|(newest, entry)| {
            debug_assert_eq!(newest, key, "get_mut promotes the requested key to newest");
            &entry.retained
        })
    }

    // How many reads so far returned an entry that may hold a stand-in.
    pub(crate) fn interim_reads(&self) -> u64 {
        self.interim_reads
    }

    pub(crate) fn fits(&self, width: u32, height: u32) -> bool {
        offscreen_byte_size(width, height) <= self.max_bytes
    }

    #[cfg(test)]
    pub(crate) fn insert(
        &mut self,
        key: LayerRasterCacheKey,
        retained: Retained,
        transient: Option<FrameTextureDescriptor>,
    ) -> bool {
        self.commit_insert(key, retained, transient)
    }

    // Commits a frame-staged layer entry after GPU submission. Only
    // `FrameCacheTxn::commit` calls this outside tests.
    pub(crate) fn commit_insert(
        &mut self,
        key: LayerRasterCacheKey,
        retained: Retained,
        transient: Option<FrameTextureDescriptor>,
    ) -> bool {
        if !self.fits(retained.texture.width, retained.texture.height) {
            return false;
        }
        if let Some(pending) = self
            .retired
            .iter()
            .position(|(_, texture)| Rc::ptr_eq(texture, &retained.texture))
        {
            self.retired.swap_remove(pending);
        }
        let bytes = offscreen_byte_size(retained.texture.width, retained.texture.height);
        self.ledger.attach(
            texture_id(&retained.texture),
            bytes,
            transient,
            retained.area(),
        );
        while self.ledger.bytes > self.max_bytes {
            let Some((_, evicted)) = self.pop_lru_entry() else {
                break;
            };
            self.release(evicted.retained);
        }
        let used = self.frame;
        if retained.pixels.is_interim() {
            self.interim_entries += 1;
        }
        if key.stable_id().is_some() {
            self.node_keyed_entries += 1;
        }
        if let Some((replaced_key, replaced)) = self.entries.push(key, Entry { retained, used }) {
            if replaced_key.stable_id().is_some() {
                self.node_keyed_entries = self.node_keyed_entries.saturating_sub(1);
            }
            self.release(replaced.retained);
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn set_idle_floor(&mut self, bytes: u64) {
        self.idle_floor = bytes;
    }

    pub(crate) fn shared_budget(&self) -> GpuMemoryBudget {
        self.shared_budget
    }

    pub(crate) fn set_budget_bytes(&mut self, bytes: u64) {
        self.shared_budget = GpuMemoryBudget::new(bytes);
        self.max_bytes = bytes;
        self.idle_floor = self.idle_floor.min(bytes);
    }

    pub(crate) fn trim_to_bytes(&mut self, max_bytes: u64) {
        while self.ledger.bytes > max_bytes {
            let Some((_, evicted)) = self.pop_lru_entry() else {
                break;
            };
            self.release(evicted.retained);
        }
    }

    pub(crate) fn discard_released(&mut self) {
        self.retired.clear();
    }

    // Applies the shared GPU memory budget and, when a host sets a
    // FreshFillLimit, caps idle retention within that shared budget.
    pub(crate) fn set_limit_budget(
        &mut self,
        limit: Option<crate::FreshFillLimit>,
        budget: GpuMemoryBudget,
    ) {
        let shared = budget.bytes();
        self.shared_budget = budget;
        self.max_bytes = shared;
        match limit {
            Some(limit) => {
                self.idle_floor = limit.idle_bytes.min(shared);
                self.idle_frames = CONSTRAINED_IDLE_FRAMES;
            }
            None => {
                self.idle_floor = 0;
                self.idle_frames = IDLE_FRAMES;
            }
        }
        self.trim_to_bytes(shared);
    }

    // Evicts cached rasters not read on the latest frame, trims constrained
    // hosts down to `idle_floor`, and drops retired textures.
    pub(crate) fn evict_unused(&mut self) {
        let active_frame = self.frame.saturating_sub(1);
        let stale: Vec<LayerRasterCacheKey> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.used < active_frame)
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            self.commit_remove(&key);
        }
        if self.idle_floor > 0 {
            while self.ledger.bytes > self.idle_floor {
                let Some((_, evicted)) = self.pop_lru_entry() else {
                    break;
                };
                self.release(evicted.retained);
            }
        }
        self.retired.clear();
    }

    // Drops every cached raster owned by a sorted slice of unmounted node ids,
    // ignoring `idle_floor` because removed node ids are never mounted again.
    pub(crate) fn remove_nodes(&mut self, nodes: &[NodeId]) {
        self.paintings.remove_nodes(nodes);
        if self.node_keyed_entries == 0 || nodes.is_empty() {
            return;
        }
        let mut stale = std::mem::take(&mut self.evict_scratch);
        stale.clear();
        stale.extend(
            self.entries
                .iter()
                .filter(|(key, _)| {
                    key.stable_id()
                        .is_some_and(|id| nodes.binary_search(&id).is_ok())
                })
                .map(|(key, _)| *key),
        );
        for key in stale.drain(..) {
            self.commit_remove(&key);
        }
        self.evict_scratch = stale;
    }

    fn pop_lru_entry(&mut self) -> Option<(LayerRasterCacheKey, Entry)> {
        let (key, entry) = self.entries.pop_lru()?;
        if key.stable_id().is_some() {
            self.node_keyed_entries = self.node_keyed_entries.saturating_sub(1);
        }
        Some((key, entry))
    }

    fn pop_entry(&mut self, key: &LayerRasterCacheKey) -> Option<Entry> {
        let entry = self.entries.pop(key)?;
        if key.stable_id().is_some() {
            self.node_keyed_entries = self.node_keyed_entries.saturating_sub(1);
        }
        Some(entry)
    }

    // Drops all cached offscreen rasters on platform memory pressure; entries
    // saved to `.pixels` upload back on the next show without shader compiles.
    pub(crate) fn clear_for_memory_pressure(&mut self) {
        while let Some((_, evicted)) = self.pop_lru_entry() {
            self.release(evicted.retained);
        }
        self.retired.clear();
    }

    pub(crate) fn note_unchanged_disk_shown(&mut self) {
        if !self.disk.awaits_frame() {
            return;
        }
        let entries = &self.entries;
        self.disk
            .shown_unchanged(|key| entries.peek(key).map(|entry| entry.retained.kept_surface()));
    }

    pub(crate) fn skip_frame(&mut self) {
        if !self.disk.awaits_frame() {
            return;
        }
        self.note_unchanged_disk_shown();
        self.disk.end_frame();
    }

    pub(crate) fn trim_idle_disk(&mut self) {
        self.disk.trim_idle();
    }

    // Ends a frame that waits for pipelines and draws nothing, which ages no
    // entry.
    pub(crate) fn end_waiting_frame(&mut self) {
        self.fills.end_frame();
        self.disk.end_frame();
    }

    // Ends a frame, releasing the rasters no frame has read for `idle_frames`,
    // down to the idle floor.
    pub(crate) fn end_frame(&mut self) {
        self.end_waiting_frame();
        // A frame that takes a layer from a picture kept around it reads none of
        // the paintings inside. Without its last one a layer that changes shows
        // its bare content until the GPU has painted the next.
        for picture in self.paintings.pictures() {
            if let Some(entry) = self.entries.get_mut(picture) {
                entry.used = self.frame;
            }
        }
        self.frame += 1;
        let oldest_kept = self.frame.saturating_sub(self.idle_frames);
        while self.ledger.bytes > self.idle_floor
            && self
                .entries
                .peek_lru()
                .is_some_and(|(_, entry)| entry.used < oldest_kept)
        {
            let Some((_, idle)) = self.pop_lru_entry() else {
                break;
            };
            self.release(idle.retained);
        }
        while !self.sparse.is_empty() {
            let sparse = std::mem::take(&mut self.sparse);
            let leaving: Vec<LayerRasterCacheKey> = self
                .entries
                .iter()
                .filter(|(_, entry)| sparse.contains(&texture_id(&entry.retained.texture)))
                .map(|(key, _)| *key)
                .collect();
            for key in leaving {
                self.commit_remove(&key);
            }
        }
    }

    fn release(&mut self, entry: Retained) {
        self.release_entry(entry, LayerRemoval::Pool);
    }

    fn release_entry(&mut self, entry: Retained, removal: LayerRemoval) {
        if entry.pixels.is_interim() {
            self.interim_entries = self.interim_entries.saturating_sub(1);
        }
        let id = texture_id(&entry.texture);
        match self.ledger.detach(id, entry.area()) {
            Some(allocation)
                if matches!(removal, LayerRemoval::Pool)
                    || allocation.transient.is_some()
                    || entry.region.is_none() =>
            {
                self.retired.push((allocation.transient, entry.texture));
            }
            Some(_) => {}
            None if self.ledger.sparse(id) && !self.sparse.contains(&id) => self.sparse.push(id),
            None => {}
        }
    }

    // Releases only the interim rasters whose awaited pipelines landed or were
    // cancelled by a worker-spawn rollback.
    pub(crate) fn drop_landed(&mut self, deferred: DeferredFills, live_epoch: u64) {
        if self.interim_entries == 0 {
            return;
        }
        let ready: Vec<LayerRasterCacheKey> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.retained.pixels.ready_to_replace(deferred, live_epoch))
            .map(|(key, _)| *key)
            .collect();
        for key in ready {
            self.commit_remove(&key);
        }
    }

    pub(crate) fn has_interim(&self) -> bool {
        self.interim_entries > 0
    }

    #[cfg(test)]
    pub(crate) fn remove(&mut self, key: &LayerRasterCacheKey) {
        self.commit_remove(key);
    }

    // Commits a frame-staged or end-of-frame layer removal.
    pub(crate) fn commit_remove(&mut self, key: &LayerRasterCacheKey) {
        self.commit_remove_as(key, LayerRemoval::Pool);
    }

    // Commits a staged layer removal with explicit pool handling for shared
    // source atlases superseded by a baked effect.
    pub(crate) fn commit_remove_as(&mut self, key: &LayerRasterCacheKey, removal: LayerRemoval) {
        if let Some(entry) = self.pop_entry(key) {
            self.release_entry(entry.retained, removal);
        }
    }

    pub(crate) fn take_released(
        &mut self,
    ) -> impl Iterator<Item = (Option<FrameTextureDescriptor>, Rc<OffscreenTarget>)> + '_ {
        self.retired
            .extract_if(.., |(_, texture)| Rc::strong_count(texture) == 1)
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.ledger.bytes + self.paintings.bytes()
    }
}

#[cfg(test)]
#[path = "tests/layer_cache_tests.rs"]
mod tests;
