use std::{
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{NodeId, collections::bounded_lru::BoundedLruCache};
use cranpose_ui_graphics::{BlendMode, FxHasher, Rect};

use super::{expand_rect, mask_rect};
use crate::{
    capture_hash::{CaptureWindow, hash_shadow_casters},
    effect_renderer::RoundedCompositeMask,
    geometry::{DevicePixelBounds, anchored_device_rect, offscreen_byte_size},
    gpu_stats::FrameStats,
    idle_pool::IDLE_FRAMES,
    offscreen::OffscreenTarget,
    pending_pipelines::{DeferredFills, RetainedPixels},
    scene::{RunDraw, ShadowDraw, ShadowOwner, SnapAnchor, TextDraw},
    scenes::{FrameScenes, LayerIndex},
};

const MAX_SHADOW_SURFACE_CACHE_ITEMS: usize = 512;

const MAX_SHADOW_SURFACE_CACHE_BYTES: u64 = 384 * 1024 * 1024;

pub(super) fn skip_shadow_draws() -> bool {
    cranpose_core::DIAGNOSTICS.skip_shadows.flag()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ShadowSurfaceCacheKey {
    pub(super) content_hash: u64,
    pixel_size: [u32; 2],
    root_scale_bits: u32,
    blur_radius_bits: u32,
}

struct CachedShadowSurface {
    target: Rc<OffscreenTarget>,
    byte_size: u64,
    // The last frame that drew the surface.
    used: u64,
    // Sole owning layout node. Cleared once another owner reads the surface.
    owner_node: Option<NodeId>,
    pixels: RetainedPixels,
}

// A surface an owner drew over, kept in place for a shadow of its size in
// the next frame, and the frame that set it aside.
struct Spare {
    target: Rc<OffscreenTarget>,
    byte_size: u64,
    since: u64,
}

// The surface an owner's shadow drew last and the frame that drew it.
struct OwnedSurface {
    key: ShadowSurfaceCacheKey,
    used: u64,
}

// The blurred shadow surfaces, kept for the frames that draw them again,
// bounded by count and by bytes. A surface no frame has drawn for
// [`IDLE_FRAMES`] goes, and so does the surface an owner, a text or a draw
// command's shadow, drew in an earlier frame once it draws a new one: an
// edited text or an animated shadow keeps one surface, not one for each
// frame it changed in. The surface it drew over waits as a spare for the
// next frame's shadow of its size, which blurs into it where it lies.
pub(crate) struct ShadowSurfaces {
    // The scene a shadow source draws through, written again for each; out
    // while a pass draws it, none before the first shadow.
    pub(super) scenes: Option<FrameScenes>,
    cache: BoundedLruCache<ShadowSurfaceCacheKey, CachedShadowSurface>,
    // The surface each owner drew last, for the owners the last frame drew.
    owners: BoundedLruCache<ShadowOwner, OwnedSurface>,
    spares: Vec<Spare>,
    evict_scratch: Vec<ShadowSurfaceCacheKey>,
    owner_scratch: Vec<ShadowOwner>,
    bytes: u64,
    spares_bytes: u64,
    max_bytes: u64,
    frame: u64,
    interim_reads: u64,
    interim_entries: usize,
}

impl ShadowSurfaces {
    pub(super) fn new() -> Self {
        Self {
            scenes: None,
            cache: BoundedLruCache::with_capacity_at_least_one(MAX_SHADOW_SURFACE_CACHE_ITEMS),
            owners: BoundedLruCache::with_capacity_at_least_one(MAX_SHADOW_SURFACE_CACHE_ITEMS),
            spares: Vec::new(),
            evict_scratch: Vec::new(),
            owner_scratch: Vec::new(),
            bytes: 0,
            spares_bytes: 0,
            max_bytes: MAX_SHADOW_SURFACE_CACHE_BYTES,
            frame: 0,
            interim_reads: 0,
            interim_entries: 0,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn spares_bytes(&self) -> u64 {
        self.spares_bytes
    }

    pub(crate) fn set_budget_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = max_bytes;
    }

    pub(crate) fn trim_spares_to_bytes(&mut self, max_bytes: u64) {
        while self.spares_bytes > max_bytes {
            let Some(spare) = self.spares.pop() else {
                self.spares_bytes = 0;
                break;
            };
            self.spares_bytes = self.spares_bytes.saturating_sub(spare.byte_size);
        }
    }

    pub(crate) fn trim_cache_to_bytes(&mut self, max_bytes: u64) {
        while self.bytes > max_bytes {
            let Some((_, evicted)) = self.cache.pop_lru() else {
                break;
            };
            self.account_removed(&evicted);
        }
    }

    pub(crate) fn remove_nodes(&mut self, nodes: &[NodeId]) {
        if nodes.is_empty() || (self.cache.is_empty() && self.owners.is_empty()) {
            return;
        }
        self.evict_scratch.clear();
        self.evict_scratch.extend(
            self.cache
                .iter()
                .filter(|(_, cached)| {
                    cached
                        .owner_node
                        .is_some_and(|node| nodes.binary_search(&node).is_ok())
                })
                .map(|(key, _)| *key),
        );
        let removed_any = !self.evict_scratch.is_empty();
        for index in 0..self.evict_scratch.len() {
            let key = self.evict_scratch[index];
            if let Some(removed) = self.cache.pop(&key) {
                self.account_removed(&removed);
            }
        }
        self.evict_scratch.clear();
        self.owner_scratch.clear();
        self.owner_scratch.extend(
            self.owners
                .iter()
                .filter(|(owner, _)| nodes.binary_search(&owner_node(**owner)).is_ok())
                .map(|(owner, _)| *owner),
        );
        for index in 0..self.owner_scratch.len() {
            let owner = self.owner_scratch[index];
            self.owners.pop(&owner);
        }
        self.owner_scratch.clear();
        if removed_any {
            self.spares.clear();
            self.spares_bytes = 0;
        }
    }

    pub(super) fn record_bytes(&self, stats: &FrameStats) {
        stats
            .shadow_surface_bytes
            .set(self.bytes.saturating_add(self.spares_bytes));
    }

    pub(super) fn interim_reads(&self) -> u64 {
        self.interim_reads
    }

    pub(super) fn has_interim(&self) -> bool {
        self.interim_entries > 0
    }

    pub(super) fn clear(&mut self) {
        self.scenes = None;
        self.cache.clear();
        self.owners.clear();
        self.spares.clear();
        self.bytes = 0;
        self.spares_bytes = 0;
        self.interim_entries = 0;
    }

    pub(super) fn get(
        &mut self,
        key: &ShadowSurfaceCacheKey,
        owner: Option<ShadowOwner>,
    ) -> Option<(Rc<OffscreenTarget>, RetainedPixels)> {
        let frame = self.frame;
        let cached = self.cache.get_mut(key)?;
        cached.used = frame;
        if cached.owner_node != owner.map(owner_node) {
            cached.owner_node = None;
        }
        if cached.pixels.is_interim() {
            self.interim_reads += 1;
        }
        let target = Rc::clone(&cached.target);
        let pixels = cached.pixels.clone();
        if let Some(owner) = owner {
            self.owners.push(
                owner,
                OwnedSurface {
                    key: *key,
                    used: frame,
                },
            );
        }
        Some((target, pixels))
    }

    // Commits a frame-staged blurred shadow surface after GPU submission.
    // The surface `owner` drew before becomes a spare unless this frame drew
    // it: a label of the same text elsewhere shares it.
    // Out of line: only a frame that stages a shadow surface runs it.
    #[inline(never)]
    pub(super) fn commit_insert(
        &mut self,
        key: ShadowSurfaceCacheKey,
        target: Rc<OffscreenTarget>,
        owner: Option<ShadowOwner>,
        sole_owner: Option<NodeId>,
        pixels: RetainedPixels,
    ) {
        let used = self.frame;
        // The push hands back the owner's earlier entry, or the least recently
        // drawn owner of a full map, which keeps its surface.
        let replaced =
            owner.and_then(
                |owner| match self.owners.push(owner, OwnedSurface { key, used }) {
                    Some((earlier_owner, earlier))
                        if earlier_owner == owner && earlier.key != key =>
                    {
                        self.remove_undrawn(&earlier.key)
                    }
                    _ => None,
                },
            );
        if let Some(replaced) = replaced {
            self.keep_spare(replaced);
        }
        let byte_size = offscreen_byte_size(target.width, target.height);
        if let Some(existing) = self.cache.pop(&key) {
            self.account_removed(&existing);
        }
        if byte_size > self.max_bytes {
            return;
        }
        self.trim_cache_to_bytes(self.max_bytes.saturating_sub(byte_size));
        if pixels.is_interim() {
            self.interim_entries += 1;
        }
        let cached = CachedShadowSurface {
            target,
            byte_size,
            used,
            owner_node: sole_owner,
            pixels,
        };
        if let Some((_, replaced)) = self.cache.push(key, cached) {
            self.account_removed(&replaced);
        }
        self.bytes = self.bytes.saturating_add(byte_size);
    }

    // Sets `target` aside for a shadow of its size in the next frame.
    pub(super) fn keep_spare(&mut self, target: Rc<OffscreenTarget>) {
        let byte_size = offscreen_byte_size(target.width, target.height);
        if self.spares_bytes.saturating_add(byte_size) > self.max_bytes {
            return;
        }
        self.spares_bytes = self.spares_bytes.saturating_add(byte_size);
        self.spares.push(Spare {
            target,
            byte_size,
            since: self.frame,
        });
    }

    // A spare `width` by `height` that no frame still holds, to blur into
    // where it lies.
    pub(super) fn take_spare(&mut self, width: u32, height: u32) -> Option<Rc<OffscreenTarget>> {
        let index = self.spares.iter().position(|spare| {
            spare.target.matches_size(width, height) && Rc::strong_count(&spare.target) == 1
        })?;
        let spare = self.spares.swap_remove(index);
        self.spares_bytes = self.spares_bytes.saturating_sub(spare.byte_size);
        Some(spare.target)
    }

    fn account_removed(&mut self, removed: &CachedShadowSurface) {
        self.bytes = self.bytes.saturating_sub(removed.byte_size);
        if removed.pixels.is_interim() {
            self.interim_entries = self.interim_entries.saturating_sub(1);
        }
    }

    // Drops the surface under `key` unless this frame drew it.
    fn remove_undrawn(&mut self, key: &ShadowSurfaceCacheKey) -> Option<Rc<OffscreenTarget>> {
        if self.cache.peek(key)?.used == self.frame {
            return None;
        }
        let removed = self.cache.pop(key)?;
        self.account_removed(&removed);
        Some(removed.target)
    }

    // Hands the spares an earlier frame set aside, which this frame's shadows
    // did not take, to `released`, the renderer's targets on their way back
    // to the offscreen pool.
    #[inline]
    pub(super) fn release_old_spares(&mut self, released: &mut Vec<OffscreenTarget>) {
        if !self.spares.is_empty() {
            self.release_old_spares_slow(released);
        }
    }

    #[inline(never)]
    fn release_old_spares_slow(&mut self, released: &mut Vec<OffscreenTarget>) {
        let frame = self.frame;
        for spare in self.spares.extract_if(.., |spare| spare.since < frame) {
            self.spares_bytes = self.spares_bytes.saturating_sub(spare.byte_size);
            if let Ok(target) = Rc::try_unwrap(spare.target) {
                released.push(target);
            }
        }
    }

    // Ends a frame. The owners the frame did not draw leave the owners, and
    // every surface no frame has drawn for [`IDLE_FRAMES`] goes. `stats`
    // takes the number of owners left.
    pub(super) fn end_frame(&mut self, stats: &FrameStats) {
        while self
            .owners
            .peek_lru()
            .is_some_and(|(_, owned)| owned.used < self.frame)
        {
            self.owners.pop_lru();
        }
        stats
            .shadow_surface_owners
            .set(u32::try_from(self.owners.len()).unwrap_or(u32::MAX));
        self.frame += 1;
        let oldest_kept = self.frame.saturating_sub(IDLE_FRAMES);
        while self
            .cache
            .peek_lru()
            .is_some_and(|(_, cached)| cached.used < oldest_kept)
        {
            let Some((_, idle)) = self.cache.pop_lru() else {
                break;
            };
            self.account_removed(&idle);
        }
    }

    // Releases only the interim blurred shadows whose awaited pipelines landed
    // or were cancelled by a worker-spawn rollback.
    pub(super) fn drop_landed(&mut self, deferred: DeferredFills, live_epoch: u64) {
        if self.interim_entries == 0 {
            return;
        }
        let ready: Vec<ShadowSurfaceCacheKey> = self
            .cache
            .iter()
            .filter(|(_, cached)| cached.pixels.ready_to_replace(deferred, live_epoch))
            .map(|(key, _)| *key)
            .collect();
        for key in ready {
            if let Some(removed) = self.cache.pop(&key) {
                self.account_removed(&removed);
            }
        }
    }
}

pub(super) fn owner_node(owner: ShadowOwner) -> NodeId {
    match owner {
        ShadowOwner::Text(node_id) => node_id,
        ShadowOwner::Command(command, _) => command.node_id,
    }
}

// The key of the surface of `shadow` that covers `device_bounds`: its
// casters by everything their pixels depend on, placed from the surface's
// corner, so a shadow moved by whole pixels finds its blur.
pub(super) fn shadow_surface_cache_key(
    shadow: &ShadowDraw,
    device_bounds: DevicePixelBounds,
    pixel_radius: f32,
    root_scale: f32,
) -> ShadowSurfaceCacheKey {
    let mut hasher = FxHasher::default();
    let surface = CaptureWindow {
        x: device_bounds.x,
        y: device_bounds.y,
        width: device_bounds.width as f32,
        height: device_bounds.height as f32,
    };
    hash_shadow_casters(shadow, surface, root_scale, &mut hasher);
    ShadowSurfaceCacheKey {
        content_hash: hasher.finish(),
        pixel_size: [device_bounds.width, device_bounds.height],
        root_scale_bits: root_scale.to_bits(),
        blur_radius_bits: pixel_radius.to_bits(),
    }
}

// Where a shadow's casters draw: its shapes' bounds and the parts of its
// texts' boxes where their glyphs put ink.
pub(crate) fn shadow_draw_bounds(shadow: &ShadowDraw) -> Option<Rect> {
    shadow
        .shapes
        .as_ref()
        .map(|run| run.bounds)
        .into_iter()
        .chain(
            shadow
                .texts
                .iter()
                .map(|text| text.glyph_reach(text.rect, text.scale)),
        )
        .reduce(|a, b| a.union(b))
}

/// The rounded mask a shadow's composite applies, in the scene's device
/// pixels: an inner shadow masks itself to its fill shape, and a shadow
/// lowered out of a clipped layer masks itself to that layer's rounded clip.
pub(crate) fn shadow_composite_mask(
    shadow: &ShadowDraw,
    snap_anchor: Option<SnapAnchor>,
    root_scale: f32,
) -> Option<RoundedCompositeMask> {
    inner_shadow_composite_mask(shadow, root_scale).or_else(|| {
        shadow.rounded_clip.map(|clip| RoundedCompositeMask {
            rect: mask_rect(anchored_device_rect(clip.rect, snap_anchor, root_scale)),
            radii: [
                clip.radii[0] * root_scale,
                clip.radii[1] * root_scale,
                clip.radii[2] * root_scale,
                clip.radii[3] * root_scale,
            ],
        })
    })
}

// A layer of `scenes` holding just a shadow's own draws, in the order they
// arrive, so the shadow source renders through the same pass encoder as
// everything else.
pub(super) fn shadow_scene(
    scenes: &mut FrameScenes,
    shapes: Option<&RunDraw>,
    texts: &[TextDraw],
    input_margin: f32,
) -> LayerIndex {
    let mut scene = scenes.open_root();
    let bank = scene.bank();
    if let Some(run) = shapes {
        bank.push_run(run.clone());
    }
    for text in texts {
        let mut source_text = text.clone();
        // Detach the shadow source draw from the foreground label's `NodeId` so
        // rendering the shadow into its offscreen target never collides with
        // the label's `text_item_cache` slot.
        source_text.node_id = NodeId(usize::MAX);
        source_text.clip = source_text
            .clip
            .map(|clip| expand_rect(clip, input_margin, input_margin));
        bank.push_text(source_text);
    }
    scene.close()
}

/// The whole device pixels a logical rect covers, or `None` when it covers
/// none or more than a texture can hold.
pub(super) fn device_pixel_bounds(
    rect: Rect,
    root_scale: f32,
    max_texture_dim: u32,
) -> Option<DevicePixelBounds> {
    let x = (rect.x * root_scale).floor();
    let y = (rect.y * root_scale).floor();
    let right = ((rect.x + rect.width) * root_scale).ceil();
    let bottom = ((rect.y + rect.height) * root_scale).ceil();
    let width = (right - x).max(0.0) as u32;
    let height = (bottom - y).max(0.0) as u32;
    if width == 0 || height == 0 || width > max_texture_dim || height > max_texture_dim {
        return None;
    }
    Some(DevicePixelBounds {
        x,
        y,
        width,
        height,
    })
}

fn inner_shadow_composite_mask(
    shadow: &ShadowDraw,
    root_scale: f32,
) -> Option<RoundedCompositeMask> {
    let run = shadow.shapes.as_ref()?;
    if !run
        .tables()
        .shapes
        .iter()
        .any(|record| record.blend_mode() == BlendMode::DstOut)
    {
        return None;
    }
    let fill = run.tables().shapes.get(0)?;
    let rect = run.placement.translated_bounds(fill.stored_rect());
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let resolved =
        cranpose_ui_graphics::RoundedCornerShape::with_radii(cranpose_ui_graphics::CornerRadii {
            top_left: fill.radii[0],
            top_right: fill.radii[1],
            bottom_right: fill.radii[2],
            bottom_left: fill.radii[3],
        })
        .resolve(rect.width, rect.height);
    let radii = [
        resolved.top_left * root_scale,
        resolved.top_right * root_scale,
        resolved.bottom_left * root_scale,
        resolved.bottom_right * root_scale,
    ];

    Some(RoundedCompositeMask {
        rect: mask_rect(anchored_device_rect(
            rect,
            run.placement.snap_anchor,
            root_scale,
        )),
        radii,
    })
}
