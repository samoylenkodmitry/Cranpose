// Bakes resting backdrop shader composites into shared cached blit atlases so
// stationary glass (such as keys beneath a scrolling panel) replays as plain
// nearest-neighbor blits instead of re-running its full runtime shader each
// frame. The baked entry is keyed by the upstream blurred input cache key plus
// shader uniforms so changing uniforms invalidates only the baked output while
// the blurred input remains live.

use std::{
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::{LayerRasterCacheKey, RasterScale};
use cranpose_ui_graphics::{BlendMode, Rect, RuntimeShader};

use super::{
    BatchedEffect, DeviceRect, FrameExecutor, LayerPass, MAX_ATLAS_DIM, PendingBackdrop,
    ResolvedComposite, ResolvedCompositeKind, StageLayout, pack_sizes_into, replayed_kind,
    square_width, surface_atlas::PackScratch,
};
use crate::{
    capture_hash::capture_hasher,
    draw_pass::{SourceContent, mask_in_target},
    effect_renderer::{
        CompositeSampleMode, QuadPlacement, RoundedCompositeMask, ShaderCompositeBatchItem,
    },
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor},
    layer_cache::{Retained, RetainedContent},
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::{
        GpuRenderer,
        admission_gate::{AdmissionGate, NodeGate},
        hash_f32_for_cache,
    },
};

const SHADED_BACKDROP_DOMAIN: u64 = 0x5348_4144_4544_4244;

#[derive(Clone, Copy)]
struct ShadedRect {
    origin: [f32; 2],
    size: (u32, u32),
    target: DeviceRect,
}

#[derive(Clone, Copy)]
struct ShadedEntry<'a> {
    node_id: NodeId,
    input_key: LayerRasterCacheKey,
    shader: &'a RuntimeShader,
    rect: ShadedRect,
}

#[derive(Clone, Copy)]
struct SheetMember {
    candidate: usize,
    pending: usize,
    slot: (u32, u32),
}

struct ShadedCandidate {
    z_index: usize,
    key: LayerRasterCacheKey,
    node_id: NodeId,
    rect: ShadedRect,
    alpha: f32,
    rounded_mask: Option<RoundedCompositeMask>,
}

#[derive(Default)]
pub(super) struct ShadedBackdropScratch {
    candidates: Vec<ShadedCandidate>,
    sizes: Vec<(u32, u32)>,
    members: Vec<SheetMember>,
    pack: PackScratch,
}

impl ShadedBackdropScratch {
    pub(super) fn clear(&mut self) {
        self.candidates.clear();
        self.members.clear();
    }
}

fn shaded_bounds(item: &PendingBackdrop<'_>, limit: u32) -> Option<ShadedRect> {
    let target = item.support.unwrap_or(item.visible);
    let finite = target.x.is_finite()
        && target.y.is_finite()
        && target.width.is_finite()
        && target.height.is_finite();
    if !finite || target.width <= 0.0 || target.height <= 0.0 {
        return None;
    }
    let origin = [target.x.floor(), target.y.floor()];
    let span_x = (target.x + target.width).ceil() - origin[0];
    let span_y = (target.y + target.height).ceil() - origin[1];
    let limit_f = limit as f32;
    if span_x <= 0.0 || span_y <= 0.0 || span_x > limit_f || span_y > limit_f {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "span_x and span_y are finite and bounded within (0.0, limit]"
    )]
    let size = (span_x as u32, span_y as u32);
    Some(ShadedRect {
        origin,
        size,
        target,
    })
}

#[inline(never)]
fn hash_f32s(hasher: &mut impl Hasher, values: &[f32]) {
    for &value in values {
        hash_f32_for_cache(value, hasher);
    }
}

#[inline(never)]
fn shaded_backdrop_key(
    item: &PendingBackdrop<'_>,
    entry: ShadedEntry<'_>,
    scale: f32,
) -> LayerRasterCacheKey {
    let ShadedRect { origin, size, .. } = entry.rect;
    let shader = entry.shader;
    let mut hasher = capture_hasher();
    SHADED_BACKDROP_DOMAIN.hash(&mut hasher);
    entry.input_key.hash(&mut hasher);
    shader.source_hash().hash(&mut hasher);
    shader.overrides_hash().hash(&mut hasher);
    let uniforms = shader.uniforms();
    uniforms.len().hash(&mut hasher);
    hash_f32s(&mut hasher, uniforms);
    hash_f32s(
        &mut hasher,
        &[
            item.capture_rect.x - origin[0],
            item.capture_rect.y - origin[1],
            item.capture_rect.width,
            item.capture_rect.height,
        ],
    );
    hash_f32s(&mut hasher, &item.layer_pixel_rect());
    item.rounded_mask.is_some().hash(&mut hasher);
    if let Some(mask) = item.rounded_mask {
        hash_f32s(
            &mut hasher,
            &[
                mask.rect[0] - origin[0],
                mask.rect[1] - origin[1],
                mask.rect[2],
                mask.rect[3],
                mask.radii[0],
                mask.radii[1],
                mask.radii[2],
                mask.radii[3],
            ],
        );
    }
    LayerRasterCacheKey::backdrop_effect(
        item.node_id,
        hasher.finish(),
        SHADED_BACKDROP_DOMAIN,
        Rect {
            x: 0.0,
            y: 0.0,
            width: size.0 as f32,
            height: size.1 as f32,
        },
        size,
        RasterScale::from_scale(scale),
    )
}

fn shaded_blit_kind(alpha: f32, slot_rect: (f32, f32, f32, f32)) -> ResolvedCompositeKind {
    ResolvedCompositeKind::Blit {
        alpha,
        blend_mode: BlendMode::SrcOver,
        rounded_mask: None,
        sample_mode: CompositeSampleMode::Nearest,
        source_viewport: Some(slot_rect),
    }
}

fn shaded_blit_composite(
    z_index: usize,
    texture: Rc<OffscreenTarget>,
    key: &LayerRasterCacheKey,
    rect: ShadedRect,
    alpha: f32,
    slot_rect: (f32, f32, f32, f32),
) -> ResolvedComposite {
    ResolvedComposite {
        z_index,
        source: texture,
        content: SourceContent::baked_backdrop(key, rect.origin, alpha),
        dest: (
            rect.origin[0],
            rect.origin[1],
            rect.size.0 as f32,
            rect.size.1 as f32,
        ),
        scissor: Some(rect.target.tuple()),
        kind: shaded_blit_kind(alpha, slot_rect),
    }
}

#[inline(never)]
fn batch_item_for<'a>(
    composite: &'a ResolvedComposite,
    cand: &ShadedCandidate,
    slot: (u32, u32),
    atlas_size: (u32, u32),
) -> Option<ShaderCompositeBatchItem<'a>> {
    let ResolvedCompositeKind::Shader {
        shader,
        layer_pixel_rect,
        source_region: Some(source_region),
        source_logical_size,
        substrate_regions,
        ..
    } = &composite.kind
    else {
        return None;
    };
    let offset = [
        cand.rect.origin[0] - slot.0 as f32,
        cand.rect.origin[1] - slot.1 as f32,
    ];
    let dest_viewport = (
        composite.dest.0 - offset[0],
        composite.dest.1 - offset[1],
        composite.dest.2,
        composite.dest.3,
    );
    let placement = QuadPlacement::in_target(dest_viewport, atlas_size)?;
    Some(ShaderCompositeBatchItem {
        source: composite.source.as_ref(),
        shader: shader.as_ref(),
        layer_pixel_rect: *layer_pixel_rect,
        source_region: Some(*source_region),
        source_logical_size: *source_logical_size,
        substrate_regions: *substrate_regions,
        rounded_mask: mask_in_target(cand.rounded_mask, offset),
        alpha: 1.0,
        scissor: Some((slot.0, slot.1, cand.rect.size.0, cand.rect.size.1)),
        dest_viewport,
        placement,
    })
}

fn shaded_entry_with_key<'a>(
    renderer: &GpuRenderer,
    item: &'a PendingBackdrop<'a>,
    input_key: LayerRasterCacheKey,
    limit: u32,
) -> Option<ShadedEntry<'a>> {
    let ab = &renderer.ablation;
    if ab.glass || ab.blur || ab.substrates {
        return None;
    }
    let shader = item.batched.and_then(BatchedEffect::shader)?;
    if !shader.position_independent() {
        return None;
    }
    Some(ShadedEntry {
        node_id: item.node_id?,
        input_key,
        shader,
        rect: shaded_bounds(item, limit)?,
    })
}

#[inline(never)]
fn shaded_content_and_key(
    renderer: &GpuRenderer,
    item: &PendingBackdrop<'_>,
    input_key: LayerRasterCacheKey,
    scale: f32,
    kind: &ResolvedCompositeKind,
    precomputed_key: Option<LayerRasterCacheKey>,
) -> (SourceContent, Option<LayerRasterCacheKey>) {
    let can_bake = matches!(
        kind,
        ResolvedCompositeKind::Shader {
            source_region: Some(_),
            ..
        }
    );
    let limit = renderer.max_texture_dim().min(MAX_ATLAS_DIM);
    if can_bake && let Some(entry) = shaded_entry_with_key(renderer, item, input_key, limit) {
        let key = precomputed_key.unwrap_or_else(|| shaded_backdrop_key(item, entry, scale));
        return (
            SourceContent::baked_backdrop(&key, entry.rect.origin, item.alpha),
            Some(key),
        );
    }
    (SourceContent::retained(&input_key), None)
}

#[inline(never)]
fn cached_backdrop_with_key(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    scale: f32,
    precomputed_key: Option<LayerRasterCacheKey>,
) -> Option<(ResolvedComposite, Option<LayerRasterCacheKey>)> {
    let key = item.key?;
    let retained = renderer.cached_layer(&key)?;
    let RetainedContent::Composite(kind) = &retained.content else {
        return None;
    };
    if let Some(gate) = item
        .node_id
        .and_then(|node_id| renderer.gates.node(node_id, NodeGate::Backdrop))
    {
        gate.hit(key);
    }
    let (width, height) = item.capture_rect.pixel_size();
    renderer
        .frame_stats
        .record_layer_cache_hit(&key, width, height);
    let source = Rc::clone(&retained.texture);
    let kind = replayed_kind(kind, item);
    let (content, shaded_key) =
        shaded_content_and_key(renderer, item, key, scale, &kind, precomputed_key);
    let composite = ResolvedComposite {
        z_index: item.z,
        source,
        content,
        dest: item.capture_rect.tuple(),
        scissor: Some(item.support.unwrap_or(item.visible).tuple()),
        kind,
    };
    Some((composite, shaded_key))
}

#[inline(never)]
fn lookup_shaded_backdrop(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    entry: ShadedEntry<'_>,
    key: LayerRasterCacheKey,
) -> Option<ResolvedComposite> {
    let retained = renderer.cached_layer(&key)?;
    let RetainedContent::Composite(ResolvedCompositeKind::Blit {
        source_viewport: Some(slot_rect),
        ..
    }) = &retained.content
    else {
        return None;
    };
    let texture = Rc::clone(&retained.texture);
    let slot_rect = *slot_rect;
    if let Some(gate) = renderer.gates.node(entry.node_id, NodeGate::BackdropShader) {
        gate.hit(key);
    }
    renderer
        .frame_stats
        .record_layer_cache_hit(&key, entry.rect.size.0, entry.rect.size.1);
    Some(shaded_blit_composite(
        item.z, texture, &key, entry.rect, item.alpha, slot_rect,
    ))
}

#[inline(never)]
fn take_cached_shader_or_input(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    scale: f32,
    limit: u32,
    pending: &mut Vec<ResolvedComposite>,
    candidates: &mut Vec<ShadedCandidate>,
) -> bool {
    let entry = item
        .key
        .and_then(|input_key| shaded_entry_with_key(renderer, item, input_key, limit));
    let mut computed_key = None;
    if let Some(entry) = entry
        && renderer
            .gates
            .node(entry.node_id, NodeGate::BackdropShader)
            .is_some()
    {
        let key = shaded_backdrop_key(item, entry, scale);
        if let Some(composite) = lookup_shaded_backdrop(renderer, item, entry, key) {
            pending.push(composite);
            return true;
        }
        computed_key = Some(key);
    }
    let Some((composite, shaded_key)) =
        cached_backdrop_with_key(renderer, item, scale, computed_key)
    else {
        return false;
    };
    let z_index = composite.z_index;
    pending.push(composite);
    if let Some((entry, key)) = entry.zip(shaded_key)
        && renderer
            .cached_layer(&entry.input_key)
            .is_some_and(|cached| matches!(cached.pixels, RetainedPixels::Final))
        && renderer.gates.observe_node(
            (entry.node_id, NodeGate::BackdropShader),
            key,
            AdmissionGate::copied_out_of_atlas,
            &mut renderer.frame_txn,
        )
    {
        candidates.push(ShadedCandidate {
            z_index,
            key,
            node_id: entry.node_id,
            rect: entry.rect,
            alpha: item.alpha,
            rounded_mask: item.rounded_mask,
        });
    }
    true
}

#[inline(never)]
fn take_cached_members<'a, 'scene>(
    renderer: &mut GpuRenderer,
    pass: &mut LayerPass<'_>,
    items: &'a mut [PendingBackdrop<'scene>],
    mut layout: Option<&mut StageLayout>,
    limit: u32,
    shaded: &mut ShadedBackdropScratch,
) -> &'a [PendingBackdrop<'scene>] {
    let scale = pass.scale;
    let mut kept = 0;
    for index in 0..items.len() {
        let Some(item) = items.get(index) else {
            break;
        };
        if !take_cached_shader_or_input(
            renderer,
            item,
            scale,
            limit,
            &mut pass.pending,
            &mut shaded.candidates,
        ) {
            items.swap(kept, index);
            if let Some(layout) = layout.as_deref_mut() {
                layout.swap_slots(kept, index);
            }
            kept += 1;
        }
    }
    if let Some(layout) = layout {
        layout.truncate_slots(kept);
    }
    items.get(..kept).unwrap_or_default()
}

#[inline(never)]
fn collect_sheet_members(
    pending: &[ResolvedComposite],
    candidates: &[ShadedCandidate],
    pack: &PackScratch,
    sheet_index: usize,
    atlas_size: (u32, u32),
    members: &mut Vec<SheetMember>,
) -> bool {
    members.clear();
    for (idx, (slot, cand)) in pack.slots.iter().zip(candidates).enumerate() {
        if let Some(placement) = slot
            && placement.atlas == sheet_index
            && let Some(pending_idx) = pending
                .iter()
                .position(|composite| composite.z_index == cand.z_index)
            && let Some(composite) = pending.get(pending_idx)
        {
            let member = SheetMember {
                candidate: idx,
                pending: pending_idx,
                slot: (placement.x, placement.y),
            };
            if batch_item_for(composite, cand, member.slot, atlas_size).is_none() {
                return false;
            }
            members.push(member);
        }
    }
    !members.is_empty()
}

#[inline(never)]
fn commit_shaded_sheet(
    renderer: &mut GpuRenderer,
    pending: &mut [ResolvedComposite],
    candidates: &[ShadedCandidate],
    members: &[SheetMember],
    atlas: &Rc<OffscreenTarget>,
    descriptor: Option<FrameTextureDescriptor>,
) {
    for member in members {
        let (Some(cand), Some(slot_out)) = (
            candidates.get(member.candidate),
            pending.get_mut(member.pending),
        ) else {
            continue;
        };
        let slot_rect = (
            member.slot.0 as f32,
            member.slot.1 as f32,
            cand.rect.size.0 as f32,
            cand.rect.size.1 as f32,
        );
        let retained = Retained::composite(
            Rc::clone(atlas),
            shaded_blit_kind(1.0, slot_rect),
            RetainedPixels::Final,
        );
        if renderer.stage_layer_insert(cand.key, retained, descriptor) {
            renderer
                .frame_txn
                .stage_node_admission(cand.node_id, NodeGate::BackdropShader);
            *slot_out = shaded_blit_composite(
                cand.z_index,
                Rc::clone(atlas),
                &cand.key,
                cand.rect,
                cand.alpha,
                slot_rect,
            );
        }
    }
}

#[inline(never)]
fn prepare_shaded_pack(
    pending: &[ResolvedComposite],
    limit: u32,
    shaded: &mut ShadedBackdropScratch,
) -> usize {
    shaded.candidates.retain(|cand| {
        pending
            .iter()
            .any(|composite| composite.z_index == cand.z_index)
    });
    if shaded.candidates.is_empty() {
        return 0;
    }
    shaded.sizes.clear();
    shaded
        .sizes
        .extend(shaded.candidates.iter().map(|c| c.rect.size));
    let shelf_width = square_width(&shaded.sizes, limit);
    pack_sizes_into(&shaded.sizes, limit, shelf_width, &mut shaded.pack);
    shaded.pack.packer.atlases().len()
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "shaded backdrop cache in its own module"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn backdrop_source_content(
        &self,
        item: &PendingBackdrop<'_>,
        input_key: LayerRasterCacheKey,
        scale: f32,
        kind: &ResolvedCompositeKind,
    ) -> SourceContent {
        shaded_content_and_key(self.renderer, item, input_key, scale, kind, None).0
    }

    pub(super) fn cached_backdrop(
        &mut self,
        item: &PendingBackdrop<'_>,
        scale: f32,
    ) -> Option<ResolvedComposite> {
        cached_backdrop_with_key(self.renderer, item, scale, None).map(|(composite, _)| composite)
    }

    pub(super) fn take_cached_stage_members<'a, 'scene>(
        &mut self,
        pass: &mut LayerPass<'_>,
        items: &'a mut [PendingBackdrop<'scene>],
        layout: Option<&mut StageLayout>,
        limit: u32,
        shaded: &mut ShadedBackdropScratch,
    ) -> &'a [PendingBackdrop<'scene>] {
        take_cached_members(self.renderer, pass, items, layout, limit, shaded)
    }

    pub(super) fn flush_shaded_backdrops(
        &mut self,
        pending: &mut [ResolvedComposite],
        limit: u32,
        shaded: &mut ShadedBackdropScratch,
    ) {
        let sheet_count = prepare_shaded_pack(pending, limit, shaded);
        for sheet_index in 0..sheet_count {
            let Some(sheet) = shaded.pack.packer.atlases().get(sheet_index) else {
                break;
            };
            let atlas_size = sheet.padded_size(limit);
            if !self.renderer.layer_cache.fits(atlas_size.0, atlas_size.1)
                || !collect_sheet_members(
                    pending,
                    &shaded.candidates,
                    &shaded.pack,
                    sheet_index,
                    atlas_size,
                    &mut shaded.members,
                )
            {
                continue;
            }
            let atlas = self.acquire_transient("Backdrop Shader Cache", atlas_size.0, atlas_size.1);
            let descriptor = self.transient_descriptor(&atlas);
            let batch = shaded.members.iter().filter_map(|member| {
                batch_item_for(
                    pending.get(member.pending)?,
                    shaded.candidates.get(member.candidate)?,
                    member.slot,
                    atlas_size,
                )
            });
            if let Ok(RetainedPixels::Final) =
                self.encode_shader_atlas(&atlas, "Backdrop Shader Cache Pass", batch)
            {
                commit_shaded_sheet(
                    self.renderer,
                    pending,
                    &shaded.candidates,
                    &shaded.members,
                    &atlas,
                    descriptor,
                );
            }
        }
        shaded.clear();
    }
}
