use std::rc::Rc;

use smallvec::SmallVec;

use crate::{gpu_stats::FrameStats, gpu_target::AtlasViewportBounds, offscreen::OffscreenTarget};

const ATLAS_SIZE_STEP: u32 = 16;

// Power-of-two upper bound for layer surface atlases and their shared clip
// viewport: a device chooses one legal power-of-two limit once from its 2D
// texture limit and GL viewport limit (when lower) and bounds both atlas
// packing and atlas projection to it, so clip-space division never changes
// while the device lives.
const MAX_SURFACE_ATLAS_DIM: u32 = 4096;

pub(crate) fn atlas_limit(max_texture_dim: u32, max_viewport_dims: Option<[u32; 2]>) -> u32 {
    let bound = match max_viewport_dims {
        Some([width, height]) => max_texture_dim.min(width).min(height),
        None => max_texture_dim,
    };
    prev_power_of_two(bound).min(MAX_SURFACE_ATLAS_DIM)
}

fn prev_power_of_two(value: u32) -> u32 {
    if value == 0 {
        return 1;
    }
    1u32 << (u32::BITS - 1 - value.leading_zeros())
}

#[derive(Clone, Copy)]
pub(super) struct AtlasPlacement {
    pub(super) atlas: usize,
    pub(super) x: u32,
    pub(super) y: u32,
}

pub(super) struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

pub(super) struct Atlas {
    width: u32,
    height: u32,
    multiple: bool,
    // A lower bound on the used width of every shelf before the last.
    // Earlier shelves only grow, so a narrow member can still fill a gap.
    prior_fill: u16,
    shelves: Vec<Shelf>,
}

impl Atlas {
    pub(super) fn padded_size(&self, limit: u32) -> (u32, u32) {
        (
            padded_dimension(self.width, limit),
            padded_dimension(self.height, limit),
        )
    }

    pub(super) fn kept_size(&self, limit: u32) -> (u32, u32) {
        if self.multiple {
            self.padded_size(limit)
        } else {
            (self.width.max(1).min(limit), self.height.max(1).min(limit))
        }
    }

    fn place_in(
        &mut self,
        atlas_index: usize,
        (shelf_limit, height_limit): (u32, u32),
        (width, height): (u32, u32),
    ) -> Option<AtlasPlacement> {
        let last_start = shelf_limit - width;
        let first = if u32::from(self.prior_fill) > last_start {
            self.shelves.len() - 1
        } else {
            0
        };
        for shelf in &mut self.shelves[first..] {
            if shelf.height >= height && shelf.x <= last_start {
                let placement = AtlasPlacement {
                    atlas: atlas_index,
                    x: shelf.x,
                    y: shelf.y,
                };
                shelf.x += width;
                self.width = self.width.max(shelf.x);
                self.multiple = true;
                return Some(placement);
            }
        }
        if self.height + height <= height_limit {
            let placement = AtlasPlacement {
                atlas: atlas_index,
                x: 0,
                y: self.height,
            };
            let filled = self.shelves.last()?.x;
            self.prior_fill = self
                .prior_fill
                .min(u16::try_from(filled).unwrap_or(u16::MAX));
            self.shelves.push(Shelf {
                y: self.height,
                height,
                x: width,
            });
            self.height += height;
            self.width = self.width.max(width);
            self.multiple = true;
            return Some(placement);
        }
        None
    }
}

// The side of the members' square, in shelf widths, past which a shelf
// width is chosen again: members that would pack more than four times taller
// than wide.
const SHELF_WIDTH_REACH: u32 = 2;

// The frames in a row whose need must fit one padding step under an atlas
// texture before the texture shrinks to the largest of those needs. A
// shorter window grew the texture again at the next busy frame: the
// gauntlet's 1,500 frames at tier 10 made 9 textures with 120 frames and 5
// with 480.
const SHRINK_FRAMES: u32 = 480;

// The textures the layer surfaces a frame draws again go into, one for the
// first atlas of a frame and one more for each further atlas. A render pass
// clears and stores its whole attachment, so a texture follows its atlases'
// need, rounded up to a padding step: one sized to the busiest recent frame
// with a step to spare drew the gauntlet's tier 10 frames at the Mate 20 X's
// size into 2.37 times their members' pixels. A texture grows on the side a
// need passes it, and shrinks once the need has fitted one step under it for
// `SHRINK_FRAMES` frames. The GL memory of a process stays at its peak, so a
// texture it replaces is let go before the new one is made. Members pack
// into one width while it holds them, so frames that differ in members
// differ in height.
pub(crate) struct SurfaceAtlases {
    format: wgpu::TextureFormat,
    limit: u32,
    viewport_bounds: AtlasViewportBounds,
    shelf_width: u32,
    pub(super) blur_scratch: ScratchPackings,
    slots: SmallVec<[AtlasSlot; 2]>,
    next_slot: usize,
    frame: u64,
}

#[derive(Default)]
struct AtlasSlot {
    texture: Option<Rc<OffscreenTarget>>,
    size: StickySize,
    last_frame: u64,
}

// How a texture's size follows the needs of the frames that draw into it: it
// grows on the side a need passes it, and shrinks to the largest need of
// `SHRINK_FRAMES` frames in a row that fitted one padding step under it.
#[derive(Default)]
struct StickySize {
    // The frames in a row whose need fitted one step under the size, and the
    // largest of those needs.
    under: u32,
    under_need: (u32, u32),
}

impl StickySize {
    // The size for a frame that needs `need`, where `kept` is the size so far.
    fn settle(&mut self, kept: Option<(u32, u32)>, need: (u32, u32)) -> (u32, u32) {
        let Some(kept) = kept else {
            self.under = 0;
            return need;
        };
        if need.0 > kept.0 || need.1 > kept.1 {
            self.under = 0;
            return (kept.0.max(need.0), kept.1.max(need.1));
        }
        if need.0 > step_below(kept.0) && need.1 > step_below(kept.1) {
            self.under = 0;
            return kept;
        }
        self.under_need = if self.under == 0 {
            need
        } else {
            (self.under_need.0.max(need.0), self.under_need.1.max(need.1))
        };
        self.under += 1;
        if self.under < SHRINK_FRAMES {
            return kept;
        }
        self.under = 0;
        self.under_need
    }
}

// The texture sizes of the blur scratch atlases, one list for each packing a
// frame makes, in the frame's order. They stick as the surface atlases' do,
// so a blur whose radius moves keeps drawing into textures of the same
// sizes, which the transient pool hands back.
#[derive(Default)]
pub(super) struct ScratchPackings {
    packings: Vec<ScratchPacking>,
    next: usize,
}

#[derive(Default)]
pub(super) struct ScratchPacking {
    sizes: Vec<(Option<(u32, u32)>, StickySize)>,
}

impl ScratchPackings {
    // The packing of the frame's next scratch packing.
    pub(super) fn next(&mut self) -> &mut ScratchPacking {
        if self.packings.len() <= self.next {
            self.packings.push(ScratchPacking::default());
        }
        self.next += 1;
        &mut self.packings[self.next - 1]
    }
}

impl ScratchPacking {
    // The texture sizes of `atlases`, into `out`.
    pub(super) fn settle(&mut self, atlases: &[Atlas], limit: u32, out: &mut Vec<(u32, u32)>) {
        if self.sizes.len() < atlases.len() {
            self.sizes.resize_with(atlases.len(), Default::default);
        }
        out.clear();
        out.extend(
            atlases
                .iter()
                .zip(&mut self.sizes)
                .map(|(atlas, (kept, size))| {
                    let settled = size.settle(*kept, atlas.padded_size(limit));
                    *kept = Some(settled);
                    settled
                }),
        );
    }
}

fn default_atlas_viewport_bounds(adapter_backend: wgpu::Backend) -> AtlasViewportBounds {
    #[cfg(target_arch = "wasm32")]
    if adapter_backend == wgpu::Backend::BrowserWebGpu {
        return AtlasViewportBounds::WithinTarget;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _: wgpu::Backend = adapter_backend;
    AtlasViewportBounds::FixedLimit
}

impl SurfaceAtlases {
    pub(crate) fn new(
        init: &crate::gpu_target::GpuRendererInit,
        format: wgpu::TextureFormat,
    ) -> Self {
        let device = &init.target.device;
        let viewport_dims = match (
            device.max_viewport_dims(),
            init.atlas_viewport.max_viewport_dims,
        ) {
            (Some([dw, dh]), Some([cw, ch])) => Some([dw.min(cw), dh.min(ch)]),
            (device_dims, cap_dims) => device_dims.or(cap_dims),
        };
        let limit = atlas_limit(device.limits().max_texture_dimension_2d, viewport_dims);
        let viewport_bounds = init
            .atlas_viewport
            .bounds
            .unwrap_or_else(|| default_atlas_viewport_bounds(init.target.adapter_backend));
        Self {
            format,
            limit,
            viewport_bounds,
            shelf_width: 0,
            blur_scratch: ScratchPackings::default(),
            slots: SmallVec::new(),
            next_slot: 0,
            frame: 0,
        }
    }

    pub(super) fn limit(&self) -> u32 {
        self.limit
    }

    pub(super) fn pass_viewport(&self, target: (u32, u32)) -> (u32, u32) {
        match self.viewport_bounds {
            AtlasViewportBounds::FixedLimit => (self.limit, self.limit),
            AtlasViewportBounds::WithinTarget => target,
        }
    }

    pub(crate) fn viewport_bounds(&self) -> AtlasViewportBounds {
        self.viewport_bounds
    }

    // The width members of `sizes` would pack into without advancing the pool's
    // sticky width yet.
    // The width members of `sizes` pack into: the width earlier frames
    // packed into, chosen again once a member is wider or the side of the
    // members' square passes `SHELF_WIDTH_REACH` times it.
    pub(super) fn shelf_width(&mut self, sizes: &[(u32, u32)], limit: u32) -> u32 {
        let square = square_width(sizes, limit);
        let widest = sizes
            .iter()
            .copied()
            .filter(|&(width, height)| width <= limit && height <= limit)
            .map(|(width, _)| width)
            .max()
            .unwrap_or(0);
        if self.shelf_width < widest || square > SHELF_WIDTH_REACH * self.shelf_width {
            self.shelf_width = padded_dimension(square.max(widest), limit);
        }
        self.shelf_width
    }

    // The texture `atlas` draws into, no side past `limit`. Its need is its
    // padded size; an atlas of more than one shelf needs the whole shelf
    // width, so a member one pixel narrower that fits one more into a shelf
    // changes no size.
    pub(super) fn acquire(
        &mut self,
        device: &wgpu::Device,
        atlas: &Atlas,
        limit: u32,
        stats: &FrameStats,
    ) -> Rc<OffscreenTarget> {
        let (mut width, height) = atlas.padded_size(limit);
        if atlas.shelves.len() > 1 {
            width = width.max(self.shelf_width);
        }
        if self.slots.len() <= self.next_slot {
            self.slots.push(AtlasSlot::default());
        }
        let slot = &mut self.slots[self.next_slot];
        self.next_slot += 1;
        slot.last_frame = self.frame;
        let kept = slot
            .texture
            .as_ref()
            .map(|texture| (texture.width, texture.height));
        let (width, height) = slot.size.settle(kept, (width, height));
        if let Some(texture) = slot
            .texture
            .as_ref()
            .filter(|texture| (texture.width, texture.height) == (width, height))
        {
            stats.record_offscreen_acquire(width, height, self.format, false);
            return Rc::clone(texture);
        }
        slot.texture = None;
        let texture = Rc::new(OffscreenTarget::new_labeled(
            device,
            self.format,
            width,
            height,
            "Layer Surface Atlas",
        ));
        stats.record_offscreen_acquire(width, height, self.format, true);
        slot.texture = Some(Rc::clone(&texture));
        texture
    }

    // Ends a frame, letting go the texture of a slot no frame used for
    // `crate::idle_pool::IDLE_FRAMES`.
    pub(crate) fn end_frame(&mut self) {
        self.frame += 1;
        self.next_slot = 0;
        self.blur_scratch.next = 0;
        let oldest_kept = self.frame.saturating_sub(crate::idle_pool::IDLE_FRAMES);
        for slot in &mut self.slots {
            if slot.last_frame < oldest_kept {
                *slot = AtlasSlot::default();
            }
        }
    }

    // Drops atlas slot textures immediately on hide or OS memory warning; any
    // live LayerCache entry still holding an Rc keeps its texture safely.
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.next_slot = 0;
        self.shelf_width = 0;
        self.blur_scratch = ScratchPackings::default();
    }

    pub(crate) fn len(&self) -> usize {
        self.textures().count()
    }

    pub(crate) fn bytes(&self) -> u64 {
        let bytes_per_pixel = crate::frame_graph::texture_format_bytes_per_pixel(self.format);
        self.textures()
            .map(|texture| u64::from(texture.width) * u64::from(texture.height) * bytes_per_pixel)
            .sum()
    }

    // Bytes of atlas slot textures held solely by `SurfaceAtlases` (not shared
    // with any live `LayerCache` entry).
    pub(crate) fn idle_bytes(&self) -> u64 {
        let bpp = crate::frame_graph::texture_format_bytes_per_pixel(self.format);
        self.slots
            .iter()
            .filter_map(|slot| slot.texture.as_ref())
            .filter(|texture| Rc::strong_count(texture) == 1)
            .map(|texture| u64::from(texture.width) * u64::from(texture.height) * bpp)
            .sum()
    }

    // Drops oldest unreferenced atlas textures until idle bytes fit `max_bytes`.
    pub(crate) fn trim_idle_to_bytes(&mut self, max_bytes: u64) {
        let bpp = crate::frame_graph::texture_format_bytes_per_pixel(self.format);
        let mut held = self.idle_bytes();
        while held > max_bytes {
            let Some(oldest) = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| {
                    slot.texture
                        .as_ref()
                        .is_some_and(|texture| Rc::strong_count(texture) == 1)
                })
                .min_by_key(|(_, slot)| slot.last_frame)
                .map(|(index, _)| index)
            else {
                break;
            };
            if let Some(texture) = self.slots[oldest].texture.take() {
                held =
                    held.saturating_sub(u64::from(texture.width) * u64::from(texture.height) * bpp);
            }
            self.slots[oldest] = AtlasSlot::default();
        }
    }

    fn textures(&self) -> impl Iterator<Item = &OffscreenTarget> {
        self.slots.iter().filter_map(|slot| slot.texture.as_deref())
    }
}

// The side of the square members of `sizes` would fill.
pub(super) fn square_width(sizes: &[(u32, u32)], limit: u32) -> u32 {
    let area: u64 = sizes
        .iter()
        .copied()
        .filter(|&(width, height)| width <= limit && height <= limit)
        .map(|(width, height)| u64::from(width) * u64::from(height))
        .sum();
    u32::try_from(area.isqrt()).unwrap_or(limit)
}

#[derive(Default)]
pub(super) struct PackScratch {
    pub(super) packer: AtlasPacker,
    order: Vec<usize>,
    pub(super) slots: Vec<Option<AtlasPlacement>>,
}

// Packs `sizes` tallest-first into shelves up to `shelf_width`, reusing
// `scratch`'s allocations across calls.
pub(super) fn pack_sizes_into(
    sizes: &[(u32, u32)],
    limit: u32,
    shelf_width: u32,
    scratch: &mut PackScratch,
) {
    scratch.packer.reset(limit, shelf_width);
    scratch.order.clear();
    scratch.order.extend(0..sizes.len());
    cranpose_ui_graphics::shared_sort::sort_positions(&mut scratch.order, &mut |a, b| {
        sizes[b].1.cmp(&sizes[a].1)
    });
    scratch.slots.clear();
    scratch.slots.resize(sizes.len(), None);
    for &pos in &scratch.order {
        let (width, height) = sizes[pos];
        scratch.slots[pos] = scratch.packer.place(width, height);
    }
}

// The padded dimension one padding step under `value`, a padded dimension.
fn step_below(value: u32) -> u32 {
    value.saturating_sub(padding_step(value))
}

fn padding_step(value: u32) -> u32 {
    (value.max(ATLAS_SIZE_STEP).next_power_of_two() / 8).max(ATLAS_SIZE_STEP)
}

pub(super) fn padded_dimension(value: u32, limit: u32) -> u32 {
    let step = padding_step(value);
    value.max(1).div_ceil(step).saturating_mul(step).min(limit)
}

/// Shelf packing of regions edge to edge into as few atlases as the
/// dimension limit allows. Nothing separates neighbours: every reader of a
/// region holds its samples to the region's own texel centers, so a
/// neighbour's texels are never read and an atlas needs no clearing.
#[derive(Default)]
pub(super) struct AtlasPacker {
    limit: u32,
    shelf_width: u32,
    atlases: Vec<Atlas>,
    active_atlases: usize,
}

impl AtlasPacker {
    #[cfg(test)]
    pub(super) fn new(limit: u32) -> Self {
        Self {
            limit,
            shelf_width: limit,
            atlases: Vec::new(),
            active_atlases: 0,
        }
    }

    pub(super) fn atlases(&self) -> &[Atlas] {
        &self.atlases[..self.active_atlases]
    }

    pub(super) fn reset(&mut self, limit: u32, shelf_width: u32) {
        self.limit = limit;
        self.shelf_width = shelf_width.clamp(1, limit);
        self.active_atlases = 0;
    }

    /// A packer whose shelves end at `width`, or at the limit when that is
    /// narrower, so its atlases grow down rather than out to the limit.
    #[cfg(test)]
    pub(super) fn with_shelf_width(self, width: u32) -> Self {
        Self {
            shelf_width: width.clamp(1, self.limit),
            ..self
        }
    }

    // Places `(width, height)` into spare space of `atlas_index` without moving
    // earlier placements or exceeding `bounds`.
    pub(super) fn place_within(
        &mut self,
        atlas_index: usize,
        bounds: (u32, u32),
        (width, height): (u32, u32),
    ) -> Option<AtlasPlacement> {
        let atlas = self
            .atlases
            .get_mut(atlas_index)
            .filter(|_| atlas_index < self.active_atlases)?;
        if width > bounds.0 || height > bounds.1 {
            return None;
        }
        atlas.place_in(atlas_index, bounds, (width, height))
    }

    pub(super) fn active_atlases(&self) -> usize {
        self.active_atlases
    }

    pub(super) fn place(&mut self, width: u32, height: u32) -> Option<AtlasPlacement> {
        self.place_from(0, width, height)
    }

    pub(super) fn place_from(
        &mut self,
        min_atlas: usize,
        width: u32,
        height: u32,
    ) -> Option<AtlasPlacement> {
        if width > self.limit || height > self.limit {
            return None;
        }
        let bounds = (self.shelf_width.max(width), self.limit);
        let start = min_atlas.min(self.active_atlases);
        for (offset, atlas) in self.atlases[start..self.active_atlases]
            .iter_mut()
            .enumerate()
        {
            let atlas_index = start + offset;
            if let Some(placement) = atlas.place_in(atlas_index, bounds, (width, height)) {
                return Some(placement);
            }
        }
        let shelf = Shelf {
            y: 0,
            height,
            x: width,
        };
        let atlas_index = self.active_atlases;
        if let Some(atlas) = self.atlases.get_mut(atlas_index) {
            atlas.width = width;
            atlas.height = height;
            atlas.multiple = false;
            atlas.prior_fill = u16::MAX;
            atlas.shelves.clear();
            atlas.shelves.push(shelf);
        } else {
            self.atlases.push(Atlas {
                width,
                height,
                multiple: false,
                prior_fill: u16::MAX,
                shelves: vec![shelf],
            });
        }
        self.active_atlases += 1;
        Some(AtlasPlacement {
            atlas: atlas_index,
            x: 0,
            y: 0,
        })
    }
}

#[cfg(test)]
#[path = "tests/frame_atlas_padding_tests.rs"]
mod atlas_padding_tests;
