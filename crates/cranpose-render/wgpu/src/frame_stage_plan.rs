// Reused backdrop stage atlas packing and execution buffers so neither cache
// hits nor misses allocate packers or per-stage scratch lists.

use std::{
    cmp::Reverse,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_ui_graphics::{BlendMode, SubstrateSpec};
use smallvec::SmallVec;

use super::{
    AtlasPacker, AtlasPlacement, BatchedEffect, Blocker, CaptureRegion, MAX_SUBSTRATES,
    PendingBackdrop, TexelRect, blur_scratch_size, capture_hasher,
    direct_page::{self, DirectPageSource},
    mean_capture_rect, substrate_size,
};
use crate::{
    draw_pass::{
        PassTarget, ResolvedComposite, ResolvedCompositeKind,
        pass_segment::{CompositesSpan, OpsSpan, PassSegmentScratch, PassSegmentSpec},
        segment_draws_anything,
    },
    geometry::SegmentTransform,
    offscreen::OffscreenTarget,
    scene::DrawOp,
    scenes::LayerIndex,
};

pub(super) type PendingBackdrops<'a> = SmallVec<[PendingBackdrop<'a>; 8]>;

#[derive(Default)]
pub(super) struct ResolveStages<'a> {
    pending: PendingBackdrops<'a>,
}

impl<'a> ResolveStages<'a> {
    pub(super) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub(super) fn reserve(&mut self, additional: usize) {
        self.pending.reserve(additional);
    }

    pub(super) fn clear(&mut self) {
        self.pending.clear();
    }

    pub(super) fn push(&mut self, mut item: PendingBackdrop<'a>) {
        item.stage = self
            .pending
            .iter()
            .filter(|other| backdrop_precedes(other, &item))
            .map(|other| other.stage + 1)
            .max()
            .unwrap_or(0);
        self.pending.push(item);
    }

    // Stops an unblocked backdrop (no overlapping backdrop beneath it) from
    // defaulting back to stage 0 ahead of an earlier paint-order stage. Keeping
    // the stage count fixed without reading cache state prevents a late
    // uncached bar from running a solo blur pass beside earlier cached scroll
    // cards, leaves backdrops anchored by an overlap directly above their
    // dependency, avoids pulling earlier still rows into a later overlay's
    // stage, and keeps cached and uncached atlas layouts identical.
    pub(super) fn sort_in_place(
        &mut self,
        sort_order: &mut Vec<usize>,
    ) -> &mut [PendingBackdrop<'a>] {
        let Some(max_stage) = self.pending.iter().map(|item| item.stage).max() else {
            return self.pending.as_mut_slice();
        };
        for index in (0..self.pending.len()).rev() {
            if self.pending[index].stage != 0 {
                continue;
            }
            let latest = self.pending[index + 1..]
                .iter()
                .filter(|later| backdrop_precedes(&self.pending[index], later))
                .map(|later| later.stage - 1)
                .min()
                .unwrap_or(max_stage);
            if latest == 0 {
                continue;
            }
            self.pending[index].stage = self.pending[..index]
                .iter()
                .filter(|earlier| earlier.stage <= latest)
                .map(|earlier| earlier.stage)
                .max()
                .unwrap_or(0);
        }
        cranpose_ui_graphics::shared_sort::sort_by_with_scratch(
            &mut self.pending,
            sort_order,
            |a, b| (a.stage, a.z).cmp(&(b.stage, b.z)),
        );
        self.pending.as_mut_slice()
    }
}

fn backdrop_precedes(earlier: &PendingBackdrop<'_>, later: &PendingBackdrop<'_>) -> bool {
    earlier.z < later.z
        && earlier
            .support
            .unwrap_or(earlier.visible)
            .intersect(later.capture_rect)
            .is_some()
}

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

pub(super) fn backdrop_cache_keys_use_pending(pass: &super::LayerPass<'_>) -> bool {
    !cranpose_core::DIAGNOSTICS.no_backdrop_cache.flag()
        && matches!(pass.beneath.base, wgpu::LoadOp::Clear(_))
        && pass
            .beneath
            .source
            .as_ref()
            .is_none_or(|source| matches!(source.base, wgpu::LoadOp::Clear(_)))
        && !matches!(
            pass.beneath.page,
            Some(super::PageBase {
                placement: super::PagePlacement::Projected { .. },
                ..
            })
        )
}

pub(super) fn to_rect(rect: super::DeviceRect) -> cranpose_ui_graphics::Rect {
    cranpose_ui_graphics::Rect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

pub(super) fn expanded_backdrop_rect(
    effect: &cranpose_ui_graphics::RenderEffect,
    visible: super::DeviceRect,
    bound: Option<super::DeviceRect>,
    scale: f32,
) -> super::DeviceRect {
    let visible_rect = to_rect(visible);
    let (anchor, bound_rect) = match bound {
        Some(rect) => {
            let rect = to_rect(rect);
            (rect, rect)
        }
        None => (
            visible_rect,
            cranpose_ui_graphics::Rect {
                x: visible.x,
                y: visible.y,
                width: 0.0,
                height: 0.0,
            },
        ),
    };
    let captured =
        cranpose_ui_graphics::effect_capture_rect(effect, visible_rect, bound_rect, scale);
    super::DeviceRect::from_rect(
        cranpose_render_common::geometry::align_capture_to_blur_grid(effect, anchor, captured),
    )
}

pub(super) fn hash_beneath<H: Hasher>(
    pass: &super::LayerPass<'_>,
    capture_rect: super::DeviceRect,
    scale: f32,
    hasher: &mut H,
) -> bool {
    if pass.start_z > 0 {
        return true;
    }
    super::hash_base(pass.beneath.base, hasher);
    let Some(segment) = pass.beneath.source.as_ref() else {
        return true;
    };
    super::hash_base(segment.base, hasher);
    let ops = super::filtered_ops(segment.scene.draw_ops(), segment.z_end, &[]);
    let shift = cranpose_ui_graphics::Point::new(-segment.placement[0], -segment.placement[1]);
    let window = super::capture_window(capture_rect.translated(shift));
    super::hash_capture_ops(segment.scene, &ops, window, scale, hasher);
    let drawn_end = segment
        .drawn
        .partition_point(|composite| composite.z_index < segment.z_end);
    let pending_end = segment
        .pending
        .partition_point(|composite| composite.z_index < segment.z_end);
    super::hash_capture_composites(
        &segment.drawn[..drawn_end],
        &segment.pending[..pending_end],
        window,
        hasher,
    )
}

pub(super) fn item_cache_signature(
    item: &PendingBackdrop<'_>,
    layout: Option<&StageLayout>,
    index: usize,
    limit: u32,
) -> u64 {
    match layout {
        Some(layout) if !atlas_independent(item) => layout.signature(index),
        _ => {
            let (width, height) = item.capture_rect.pixel_size();
            u64::from(width <= limit && height <= limit)
        }
    }
}

pub(super) fn atlas_independent(item: &PendingBackdrop<'_>) -> bool {
    item.batched.is_some_and(|effect| {
        effect
            .shader()
            .is_some_and(|shader| shader.position_independent())
            && effect.substrates().is_empty()
    })
}

#[derive(Default)]
pub(super) struct StagePlanScratch {
    packer: AtlasPacker,
    side_packer: AtlasPacker,
    side_requests: Vec<((u32, u32), SideSlotTarget)>,
    pub(super) sort_order: Vec<usize>,
    pub(super) layout: StageLayout,
    pub(super) blockers: Vec<Blocker>,
    pub(super) view_members: Vec<(usize, AtlasPlacement)>,
    pub(super) page_members: Vec<(usize, AtlasPlacement)>,
    pub(super) capture_regions: Vec<CaptureRegion>,
    pub(super) singles: Vec<Option<Rc<OffscreenTarget>>>,
    pub(super) outputs: Vec<ResolvedComposite>,
}

impl StagePlanScratch {
    pub(super) fn clear_outputs(&mut self) {
        self.blockers.clear();
        self.view_members.clear();
        self.page_members.clear();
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
            cranpose_ui_graphics::shared_sort::sort_by_with_scratch(
                &mut self.side_requests,
                &mut self.sort_order,
                |((aw, ah), _), ((bw, bh), _)| {
                    (Reverse(*ah), Reverse(*aw)).cmp(&(Reverse(*bh), Reverse(*bw)))
                },
            );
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

    pub(super) fn fill_capture_regions(&mut self, items: &[PendingBackdrop<'_>]) {
        self.capture_regions.clear();
        self.capture_regions
            .extend(
                self.view_members
                    .iter()
                    .map(|&(index, placement)| CaptureRegion {
                        z: items[index].z,
                        rect: items[index].capture_rect,
                        origin: [placement.x as f32, placement.y as f32],
                    }),
            );
    }

    // Maps every member of `view_members` to its own texel rect on `pass.page`
    // when the page already holds the final backdrop pixels (no parent backdrop,
    // materialized page contents, no unflushed fixups, every rect on whole
    // in-bounds texels) and every output reads only the side blur atlas so the
    // page texture is never copied into a transient capture atlas or written to.
    pub(super) fn try_page_source_members(
        &mut self,
        pass: &mut super::LayerPass<'_>,
        items: &[PendingBackdrop<'_>],
        capture: &mut CaptureScratch,
    ) -> DirectPageSource {
        let layer_index = pass.layer.layer();
        if pass.beneath.page.is_some() || !matches!(pass.load_op, None | Some(wgpu::LoadOp::Load)) {
            return DirectPageSource::None;
        }
        let mode = direct_page::source_mode(pass, &self.view_members, items, &self.layout);
        if mode == DirectPageSource::None {
            return DirectPageSource::None;
        }
        self.page_members.clear();
        self.capture_regions.clear();
        let offset = pass.page.offset;
        let (page_w, page_h) = (
            pass.page.texture.width as f32,
            pass.page.texture.height as f32,
        );
        for &(index, placement) in &self.view_members {
            let rect = items[index].capture_rect;
            let (dx, dy) = (rect.x - offset[0], rect.y - offset[1]);
            if dx < 0.0
                || dy < 0.0
                || rect.width <= 0.0
                || rect.height <= 0.0
                || dx > page_w
                || dy > page_h
                || rect.width > page_w
                || rect.height > page_h
            {
                return DirectPageSource::None;
            }
            let Some(copy) = pass.page.copy(rect, &pass.page.texture, [0.0, 0.0]) else {
                return DirectPageSource::None;
            };
            self.page_members.push((
                index,
                AtlasPlacement {
                    atlas: placement.atlas,
                    x: copy.source_origin[0],
                    y: copy.source_origin[1],
                },
            ));
            self.capture_regions.push(CaptureRegion {
                z: items[index].z,
                rect,
                origin: [dx, dy],
            });
        }
        super::ensure_sorted_by_key(pass.pending, super::composite_z);
        capture.clear();
        let fixes_up = capture.prepare(
            pass,
            &self.capture_regions,
            pass.page.pass_target(),
            layer_index,
        );
        capture.clear();
        if fixes_up {
            DirectPageSource::None
        } else {
            mode
        }
    }
}

const MAX_COMPOSITE_SPLITS: u8 = 4;

#[derive(Clone, Copy)]
enum SplitEdge {
    Bottom(f32),
    Top(f32),
    Right(f32),
    Left(f32),
}

// Partitions a composite along exact whole-pixel edges of an earlier blocker so
// any disjoint span that feeds a later backdrop stage flushes onto the page
// instead of forcing the whole stage into a fix-up capture atlas pass.
pub(super) fn release_split_composite(
    composite: ResolvedComposite,
    page_offset: [f32; 2],
    stage_blockers: usize,
    holes: &mut Vec<Blocker>,
    now: &mut Vec<ResolvedComposite>,
    pending: &mut Vec<ResolvedComposite>,
) {
    let mut stack = SmallVec::<[(ResolvedComposite, u8); 4]>::new();
    stack.push((composite, MAX_COMPOSITE_SPLITS));
    while let Some((mut piece, remaining)) = stack.pop() {
        let Some(coverage) = super::composite_coverage(&piece) else {
            continue;
        };
        let mut partial = None;
        let mut fully_covered = false;
        for hole in holes.iter().filter(|hole| hole.z < piece.z_index) {
            if let Some(overlap) = hole.rect.intersect(coverage) {
                if overlap == coverage {
                    fully_covered = true;
                    break;
                }
                partial.get_or_insert(hole.rect);
            }
        }
        if fully_covered {
            pending.push(piece);
            continue;
        }
        let Some(blocker) = partial else {
            now.push(piece);
            continue;
        };
        let later = &holes[..stage_blockers];
        if remaining > 0
            && let Some((freed_scissor, rest_scissor)) =
                best_blocker_split(&piece, coverage, blocker, page_offset, later)
        {
            let mut freed = piece.clone();
            freed.scissor = Some(freed_scissor);
            piece.scissor = Some(rest_scissor);
            stack.push((piece, remaining - 1));
            stack.push((freed, remaining - 1));
            continue;
        }
        holes.push(Blocker {
            z: piece.z_index,
            rect: coverage,
        });
        pending.push(piece);
    }
}

type ScissorTuple = (f32, f32, f32, f32);

fn exact_span(start: f32, end: f32) -> Option<f32> {
    let end = if end == 0.0 { 0.0 } else { end };
    let span = end - start;
    (end > start && (start + span).to_bits() == end.to_bits()).then_some(span)
}

fn split_scissors(edge: SplitEdge, bounds: ScissorTuple) -> Option<(ScissorTuple, ScissorTuple)> {
    let (left, top, right, bottom) = bounds;
    let width = exact_span(left, right)?;
    let height = exact_span(top, bottom)?;
    match edge {
        SplitEdge::Bottom(cut) | SplitEdge::Top(cut) => {
            if cut.fract() != 0.0 {
                return None;
            }
            let upper = (left, top, width, exact_span(top, cut)?);
            let lower = (left, cut, width, exact_span(cut, bottom)?);
            Some(match edge {
                SplitEdge::Top(_) => (upper, lower),
                _ => (lower, upper),
            })
        }
        SplitEdge::Right(cut) | SplitEdge::Left(cut) => {
            if cut.fract() != 0.0 {
                return None;
            }
            let west = (left, top, exact_span(left, cut)?, height);
            let east = (cut, top, exact_span(cut, right)?, height);
            Some(match edge {
                SplitEdge::Left(_) => (west, east),
                _ => (east, west),
            })
        }
    }
}

fn best_blocker_split(
    composite: &ResolvedComposite,
    coverage: super::DeviceRect,
    blocker: super::DeviceRect,
    page_offset: [f32; 2],
    later_blockers: &[Blocker],
) -> Option<(ScissorTuple, ScissorTuple)> {
    if page_offset[0].fract() != 0.0 || page_offset[1].fract() != 0.0 {
        return None;
    }
    let base = composite
        .scissor
        .map_or(coverage, super::DeviceRect::from_tuple);
    let bounds = (
        base.x.floor(),
        base.y.floor(),
        (base.x + base.width).ceil(),
        (base.y + base.height).ceil(),
    );
    let edges = [
        SplitEdge::Bottom(blocker.y + blocker.height),
        SplitEdge::Top(blocker.y),
        SplitEdge::Right(blocker.x + blocker.width),
        SplitEdge::Left(blocker.x),
    ];
    let mut best: Option<(f32, ScissorTuple, ScissorTuple)> = None;
    for edge in edges {
        let Some((freed_scissor, rest_scissor)) = split_scissors(edge, bounds) else {
            continue;
        };
        let Some(freed_cov) = coverage.intersect(super::DeviceRect::from_tuple(freed_scissor))
        else {
            continue;
        };
        let rest_cov = coverage.intersect(super::DeviceRect::from_tuple(rest_scissor));
        let mut feeds_later = false;
        let mut straddles_later = false;
        for later in later_blockers
            .iter()
            .filter(|later| later.z > composite.z_index)
        {
            if later.rect.intersect(freed_cov).is_some() {
                feeds_later = true;
                if rest_cov.is_some_and(|rest| later.rect.intersect(rest).is_some()) {
                    straddles_later = true;
                    break;
                }
            }
        }
        if !feeds_later || straddles_later {
            continue;
        }
        let area = freed_cov.width * freed_cov.height;
        if best.is_none_or(|(best_area, _, _)| area > best_area) {
            best = Some((area, freed_scissor, rest_scissor));
        }
    }
    best.map(|(_, freed, rest)| (freed, rest))
}

#[derive(Clone, Copy)]
pub(super) struct CaptureOwn {
    pub(super) offset: [f32; 2],
    pub(super) own_end: usize,
    pub(super) scissor: (u32, u32, u32, u32),
}

#[derive(Default)]
pub(super) struct CaptureScratch {
    pub(super) fixups: Vec<OpsSpan>,
    pub(super) own: Vec<Option<CaptureOwn>>,
    pub(super) segments: PassSegmentScratch,
}

impl CaptureScratch {
    pub(super) fn clear(&mut self) {
        self.fixups.clear();
        self.own.clear();
        self.segments.clear();
    }

    pub(super) fn prepare(
        &mut self,
        pass: &super::LayerPass<'_>,
        regions: &[CaptureRegion],
        target: PassTarget<'_>,
        layer_index: LayerIndex,
    ) -> bool {
        let mut fixes_up = false;
        for region in regions {
            let fixup = push_pending_draw_ops(
                pass.layer.draw_ops(),
                (pass.drawn_z, region.z),
                pass.excluded,
                pass.deferred,
                &mut self.segments.ops,
            );
            let own = pass.window().cut(region.rect).map(|own| {
                let offset = super::region_offset(region);
                let own_end = pass.pending.partition_point(|c| c.z_index < region.z);
                let scissor = (
                    (own.x - offset[0]) as u32,
                    (own.y - offset[1]) as u32,
                    own.width as u32,
                    own.height as u32,
                );
                let spec =
                    own_segment_spec(layer_index, fixup, own_end, offset, scissor, pass.scale);
                let seg = spec.resolve(
                    pass.layer,
                    pass.deferred,
                    pass.pending,
                    &self.segments.ops,
                    &[],
                );
                fixes_up |= segment_draws_anything(target, &seg);
                CaptureOwn {
                    offset,
                    own_end,
                    scissor,
                }
            });
            self.fixups.push(fixup);
            self.own.push(own);
        }
        fixes_up
    }

    pub(super) fn build_segments(
        &mut self,
        pass: &super::LayerPass<'_>,
        regions: &[CaptureRegion],
        layer_index: LayerIndex,
    ) {
        let page_untouched = pass.page_untouched();
        let clear_transparent = matches!(
            super::shaded_backdrop::capture_clear_op(pass),
            wgpu::LoadOp::Clear(color) if color == wgpu::Color::TRANSPARENT
        );
        for ((region, &fixup), &own) in regions.iter().zip(&self.fixups).zip(&self.own) {
            let base_start = self.segments.composites.len();
            if let Some(base) = pass
                .beneath
                .page
                .as_ref()
                .and_then(|b| b.under(region.rect))
            {
                self.segments.composites.push(base);
            }
            if !page_untouched && let Some(blit) = pass.page.blit(region.rect) {
                self.segments.composites.push(blit);
            }
            // The first unmasked blit into a freshly cleared transparent region
            // is identical under `Src` and avoids blending over fast-cleared tiles.
            if clear_transparent
                && let Some(first) = self.segments.composites.get_mut(base_start)
                && let ResolvedCompositeKind::Blit {
                    blend_mode: mode @ BlendMode::SrcOver,
                    rounded_mask: None,
                    ..
                } = &mut first.kind
            {
                *mode = BlendMode::Src;
            }
            let base_end = self.segments.composites.len();
            let (region_width, region_height) = region.rect.pixel_size();
            self.segments.specs.push(PassSegmentSpec {
                scene: None,
                ops: OpsSpan::Empty,
                composites: CompositesSpan::Scratch(base_start, base_end),
                offset: super::region_offset(region),
                scissor: Some((
                    region.origin[0] as u32,
                    region.origin[1] as u32,
                    region_width,
                    region_height,
                )),
                first_run_window: None,
                transform: SegmentTransform::IDENTITY,
                scale: pass.scale,
            });
            if let Some(own) = own {
                self.segments.specs.push(own_segment_spec(
                    layer_index,
                    fixup,
                    own.own_end,
                    own.offset,
                    own.scissor,
                    pass.scale,
                ));
            }
        }
    }
}

fn own_segment_spec(
    layer_index: LayerIndex,
    ops: OpsSpan,
    own_end: usize,
    offset: [f32; 2],
    scissor: (u32, u32, u32, u32),
    scale: f32,
) -> PassSegmentSpec {
    PassSegmentSpec {
        scene: Some(layer_index),
        ops,
        composites: CompositesSpan::Pending(0, own_end),
        offset,
        scissor: Some(scissor),
        first_run_window: None,
        transform: SegmentTransform::IDENTITY,
        scale,
    }
}

pub(super) fn push_z_ordered_ops(ops: &[DrawOp], scratch: &mut Vec<DrawOp>) -> OpsSpan {
    let end = ops.partition_point(|op| op.z_index() < usize::MAX);
    let range = &ops[..end];
    if range.is_empty() {
        return OpsSpan::Empty;
    }
    if range.is_sorted_by_key(super::draw_op_z) {
        return OpsSpan::Layer(0, end);
    }
    let start = scratch.len();
    scratch.extend_from_slice(range);
    super::ensure_sorted_by_key(&mut scratch[start..], super::draw_op_z);
    OpsSpan::Scratch(start, scratch.len())
}

pub(super) fn push_pending_draw_ops(
    scene_ops: &[DrawOp],
    (drawn_z, z): (usize, usize),
    excluded: &[(usize, usize)],
    deferred: &[DrawOp],
    scratch: &mut Vec<DrawOp>,
) -> OpsSpan {
    let (base_start, base_end) = if z <= drawn_z {
        (0, 0)
    } else {
        (
            scene_ops.partition_point(|op| op.z_index() < drawn_z),
            scene_ops.partition_point(|op| op.z_index() < z),
        )
    };
    let deferred_end = deferred.partition_point(|op| op.z_index() < z);
    if base_start == base_end {
        return if deferred_end == 0 {
            OpsSpan::Empty
        } else {
            OpsSpan::Deferred(0, deferred_end)
        };
    }
    if excluded.is_empty() && deferred_end == 0 {
        return OpsSpan::Layer(base_start, base_end);
    }
    let out_start = scratch.len();
    if excluded.is_empty() {
        scratch.extend_from_slice(&scene_ops[base_start..base_end]);
    } else {
        scratch.extend(
            scene_ops[base_start..base_end]
                .iter()
                .copied()
                .filter(|op| {
                    !excluded
                        .iter()
                        .any(|(from, to)| op.z_index() >= *from && op.z_index() < *to)
                }),
        );
    }
    if scratch.len() == out_start {
        return if deferred_end == 0 {
            OpsSpan::Empty
        } else {
            OpsSpan::Deferred(0, deferred_end)
        };
    }
    if deferred_end > 0 {
        scratch.extend_from_slice(&deferred[..deferred_end]);
        super::ensure_sorted_by_key(&mut scratch[out_start..], super::draw_op_z);
    }
    OpsSpan::Scratch(out_start, scratch.len())
}
