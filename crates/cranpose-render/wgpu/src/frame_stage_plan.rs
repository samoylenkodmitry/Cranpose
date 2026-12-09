// Reused backdrop stage atlas packing and execution buffers so neither cache
// hits nor misses allocate packers or per-stage scratch lists.

use std::{
    cmp::Reverse,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_ui_graphics::SubstrateSpec;
use smallvec::SmallVec;

use super::{
    AtlasPacker, AtlasPlacement, BatchedEffect, Blocker, CaptureRegion, MAX_SUBSTRATES,
    PendingBackdrop, TexelRect, blur_scratch_size, capture_hasher, mean_capture_rect,
    substrate_size,
};
use crate::{draw_pass::ResolvedComposite, offscreen::OffscreenTarget};

#[derive(Clone, Copy)]
pub(super) struct PlannedSubstrate {
    pub(super) spec: SubstrateSpec,
    pub(super) size: (u32, u32),
    pub(super) work_size: (u32, u32),
    pub(super) atlas_slot: Option<TexelRect>,
}

pub(super) type PlannedSubstrates = SmallVec<[PlannedSubstrate; MAX_SUBSTRATES]>;

#[derive(Clone, Default)]
pub(super) struct SideSlots {
    pub(super) blur: Option<TexelRect>,
    pub(super) substrates: SmallVec<[Option<TexelRect>; MAX_SUBSTRATES]>,
}

#[derive(Clone, Copy)]
enum SideSlotTarget {
    Blur(usize),
    Substrate(usize, usize),
}

pub(super) struct AtlasView<'a> {
    pub(super) layout: &'a StageLayout,
    pub(super) atlas: usize,
    pub(super) members: &'a [(usize, AtlasPlacement)],
}

impl AtlasView<'_> {
    pub(super) fn size(&self) -> (u32, u32) {
        self.layout.atlas_sizes[self.atlas]
    }

    pub(super) fn side_size(&self) -> (u32, u32) {
        self.layout.side_sizes[self.atlas]
    }

    pub(super) fn substrates(&self, index: usize) -> &[PlannedSubstrate] {
        &self.layout.substrates[index]
    }

    pub(super) fn side(&self, index: usize) -> &SideSlots {
        &self.layout.side[index]
    }
}

#[derive(Default)]
pub(super) struct StageLayout {
    pub(super) atlas_sizes: Vec<(u32, u32)>,
    pub(super) placements: Vec<Option<AtlasPlacement>>,
    pub(super) substrates: Vec<PlannedSubstrates>,
    pub(super) side_sizes: Vec<(u32, u32)>,
    pub(super) side: Vec<SideSlots>,
}

impl StageLayout {
    pub(super) fn swap_slots(&mut self, a: usize, b: usize) {
        self.placements.swap(a, b);
        self.substrates.swap(a, b);
        self.side.swap(a, b);
    }

    pub(super) fn truncate_slots(&mut self, len: usize) {
        self.placements.truncate(len);
        self.substrates.truncate(len);
        self.side.truncate(len);
    }

    pub(super) fn signature(&self, index: usize) -> u64 {
        let mut hasher = capture_hasher();
        match self.placements[index] {
            Some(placement) => {
                1u8.hash(&mut hasher);
                self.atlas_sizes[placement.atlas].hash(&mut hasher);
                (placement.x, placement.y).hash(&mut hasher);
                self.side_sizes[placement.atlas].hash(&mut hasher);
            }
            None => 0u8.hash(&mut hasher),
        }
        for planned in &self.substrates[index] {
            match planned.spec {
                SubstrateSpec::Mean => 2u8.hash(&mut hasher),
                SubstrateSpec::Average { block } => {
                    0u8.hash(&mut hasher);
                    block.hash(&mut hasher);
                }
                SubstrateSpec::Blur { radius_px } => {
                    1u8.hash(&mut hasher);
                    radius_px.to_bits().hash(&mut hasher);
                }
            }
            planned.size.hash(&mut hasher);
            planned.atlas_slot.hash(&mut hasher);
        }
        self.side[index].blur.hash(&mut hasher);
        self.side[index].substrates.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Default)]
pub(super) struct StagePlanScratch {
    packer: AtlasPacker,
    side_packer: AtlasPacker,
    side_requests: Vec<((u32, u32), SideSlotTarget)>,
    pub(super) layout: StageLayout,
    pub(super) blockers: Vec<Blocker>,
    pub(super) view_members: Vec<(usize, AtlasPlacement)>,
    pub(super) capture_regions: Vec<CaptureRegion>,
    pub(super) singles: Vec<Option<Rc<OffscreenTarget>>>,
    pub(super) outputs: Vec<ResolvedComposite>,
}

impl StagePlanScratch {
    pub(super) fn clear_outputs(&mut self) {
        self.blockers.clear();
        self.view_members.clear();
        self.capture_regions.clear();
        self.singles.clear();
        self.outputs.clear();
    }

    // Places every batched member in item order because `StageLayout::signature`
    // feeds `backdrop_cache_key`; keeping item order keeps earlier still members
    // at fixed slots when a later member changes size.
    pub(super) fn plan(&mut self, items: &[PendingBackdrop<'_>], limit: u32, shelf_width: u32) {
        self.pack_primary(items, limit, shelf_width);
        self.layout.atlas_sizes.clear();
        self.layout.atlas_sizes.extend(
            self.packer
                .atlases()
                .iter()
                .map(|atlas| atlas.padded_size(limit)),
        );
        self.layout.side_sizes.clear();
        self.layout
            .side_sizes
            .resize(self.layout.atlas_sizes.len(), (0, 0));
        self.pack_side_slots(items, limit);
    }

    fn pack_primary(&mut self, items: &[PendingBackdrop<'_>], limit: u32, shelf_width: u32) {
        self.packer.reset(limit, shelf_width);
        let placements = &mut self.layout.placements;
        placements.clear();
        placements.resize(items.len(), None);
        for (index, item) in items.iter().enumerate() {
            if item.batched.is_none() {
                continue;
            }
            let (width, height) = item.capture_rect.pixel_size();
            placements[index] = self.packer.place(width, height);
        }
        let substrates = &mut self.layout.substrates;
        for entry in substrates.iter_mut() {
            entry.clear();
        }
        substrates.resize_with(items.len(), PlannedSubstrates::new);
        for (index, item) in items.iter().enumerate() {
            let Some(placement) = placements[index] else {
                continue;
            };
            let batched = item.batched.expect("a placed item is batched");
            let in_atlas = batched.blur().is_none();
            for spec in batched.substrates() {
                let size = substrate_size(*spec, item.capture_rect.pixel_size());
                let atlas_slot = if in_atlas {
                    let Some(slot) = self
                        .packer
                        .place(size.0, size.1)
                        .filter(|slot| slot.atlas == placement.atlas)
                    else {
                        break;
                    };
                    Some((slot.x, slot.y, size.0, size.1))
                } else {
                    None
                };
                substrates[index].push(PlannedSubstrate {
                    spec: *spec,
                    size,
                    work_size: match spec {
                        SubstrateSpec::Mean => (1, mean_capture_rect(item).pixel_size().1),
                        _ => size,
                    },
                    atlas_slot,
                });
            }
        }
    }

    fn pack_side_slots(&mut self, items: &[PendingBackdrop<'_>], limit: u32) {
        let side = &mut self.layout.side;
        for entry in side.iter_mut() {
            entry.blur = None;
            entry.substrates.clear();
        }
        side.resize_with(items.len(), SideSlots::default);
        let placements = &self.layout.placements;
        let substrates = &self.layout.substrates;
        for (atlas_index, side_size) in self.layout.side_sizes.iter_mut().enumerate() {
            self.side_requests.clear();
            for (index, slots) in side.iter_mut().enumerate() {
                if !placements[index].is_some_and(|placement| placement.atlas == atlas_index) {
                    continue;
                }
                if let Some(blur) = items[index].batched.and_then(BatchedEffect::blur) {
                    let (width, height) = items[index].capture_rect.pixel_size();
                    let size = blur_scratch_size(blur.radius_x, blur.radius_y, width, height);
                    self.side_requests.push((size, SideSlotTarget::Blur(index)));
                }
                slots.substrates.resize(substrates[index].len(), None);
                for (order, planned) in substrates[index].iter().enumerate() {
                    self.side_requests
                        .push((planned.work_size, SideSlotTarget::Substrate(index, order)));
                }
            }
            self.side_requests
                .sort_unstable_by_key(|((width, height), _)| (Reverse(*height), Reverse(*width)));
            self.side_packer.reset(limit, limit);
            for &((width, height), target) in &self.side_requests {
                let rect = self
                    .side_packer
                    .place(width, height)
                    .filter(|slot| slot.atlas == 0)
                    .map(|slot| (slot.x, slot.y, width, height));
                match target {
                    SideSlotTarget::Blur(index) => side[index].blur = rect,
                    SideSlotTarget::Substrate(index, order) => side[index].substrates[order] = rect,
                }
            }
            *side_size = self
                .side_packer
                .atlases()
                .first()
                .map_or((0, 0), |atlas| atlas.padded_size(limit));
        }
    }

    pub(super) fn fill_view_members(&mut self, atlas_index: usize) -> bool {
        self.view_members.clear();
        self.view_members
            .extend(
                self.layout
                    .placements
                    .iter()
                    .enumerate()
                    .filter_map(|(index, placement)| {
                        placement
                            .filter(|placement| placement.atlas == atlas_index)
                            .map(|placement| (index, placement))
                    }),
            );
        !self.view_members.is_empty()
    }
}
