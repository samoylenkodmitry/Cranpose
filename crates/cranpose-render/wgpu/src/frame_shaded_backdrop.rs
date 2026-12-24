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
    BatchedEffect, CaptureRegion, DeviceRect, FrameExecutor, LayerPass, MAX_ATLAS_DIM,
    PendingBackdrop, ResolvedComposite, ResolvedCompositeKind, StageLayout, composite_z,
    ensure_sorted_by_key, pack_sizes_into, replayed_kind, square_width, surface_atlas::PackScratch,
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
    pad: (u32, u32),
    pack_size: (u32, u32),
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

#[derive(Clone, Copy)]
struct ShadedKeys {
    content_hash: u64,
    cache_key: LayerRasterCacheKey,
}

struct ShadedCandidate {
    z_index: usize,
    keys: ShadedKeys,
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
    regions: Vec<CaptureRegion>,
    pack: PackScratch,
}

impl ShadedBackdropScratch {
    pub(super) fn clear(&mut self) {
        self.candidates.clear();
        self.members.clear();
        self.regions.clear();
    }
}

fn shaded_bounds(item: &PendingBackdrop<'_>, limit: u32) -> Option<ShadedRect> {
    let target = item.support.unwrap_or(item.visible);
    let capture = item.capture_rect;
    let finite = [
        target.x,
        target.y,
        target.width,
        target.height,
        capture.x,
        capture.y,
        capture.width,
        capture.height,
    ]
    .into_iter()
    .all(f32::is_finite);
    if !finite || target.width.min(target.height) <= 0.0 {
        return None;
    }
    let origin = [target.x.floor(), target.y.floor()];
    let right = (target.x + target.width).ceil();
    let bottom = (target.y + target.height).ceil();
    let span_x = right - origin[0];
    let span_y = bottom - origin[1];
    let cap_origin = [capture.x.floor(), capture.y.floor()];
    let pad_x = origin[0] - cap_origin[0];
    let pad_y = origin[1] - cap_origin[1];
    let pack_x = (capture.x + capture.width).ceil() - cap_origin[0];
    let pack_y = (capture.y + capture.height).ceil() - cap_origin[1];
    let within_capture = origin[0] >= capture.x.max(0.0)
        && origin[1] >= capture.y.max(0.0)
        && right <= capture.x + capture.width
        && bottom <= capture.y + capture.height;
    let valid_extent = span_x.min(span_y).min(pack_x).min(pack_y) > 0.0
        && pad_x.min(pad_y) >= 0.0
        && pack_x.max(pack_y) <= limit as f32;
    if !within_capture || !valid_extent {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "span, pad and pack dimensions are finite and bounded within [0.0, limit]"
    )]
    let (size, pad, pack_size) = (
        (span_x as u32, span_y as u32),
        (pad_x as u32, pad_y as u32),
        (pack_x as u32, pack_y as u32),
    );
    Some(ShadedRect {
        origin,
        size,
        pad,
        pack_size,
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
fn shaded_backdrop_keys(
    item: &PendingBackdrop<'_>,
    entry: ShadedEntry<'_>,
    scale: f32,
) -> ShadedKeys {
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
    let content_hash = hasher.finish();
    // Mix screen `origin` only into the cache slot key so `SourceContent` stays
    // translation-invariant for nested scrolling backdrops while pre-blended
    // `BlendMode::Src` slots are reused only at their seeded screen position.
    hash_f32s(&mut hasher, &origin);
    let cache_key = LayerRasterCacheKey::backdrop_effect(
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
    );
    ShadedKeys {
        content_hash,
        cache_key,
    }
}

// Each slot is seeded with the scene beneath the backdrop before shading in
// the same composition format and SrcOver blend state, so replacing with
// `BlendMode::Src` avoids 8-bit double rounding along rounded-corner edges.
fn shaded_blit_kind(alpha: f32, slot_rect: (f32, f32, f32, f32)) -> ResolvedCompositeKind {
    ResolvedCompositeKind::Blit {
        alpha,
        blend_mode: BlendMode::Src,
        rounded_mask: None,
        sample_mode: CompositeSampleMode::Nearest,
        source_viewport: Some(slot_rect),
    }
}

fn shaded_blit_composite(
    z_index: usize,
    texture: Rc<OffscreenTarget>,
    content_hash: u64,
    rect: ShadedRect,
    alpha: f32,
    slot_rect: (f32, f32, f32, f32),
) -> ResolvedComposite {
    ResolvedComposite {
        z_index,
        source: texture,
        content: SourceContent::baked_backdrop(&content_hash, rect.origin, alpha),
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
    // Keep each shader's capture viewport unclamped inside its atlas slot so
    // `QuadPlacement::in_target` matches the page pass UV mapping bit for bit.
    let vis_slot = (slot.0 + cand.rect.pad.0, slot.1 + cand.rect.pad.1);
    let offset = [
        cand.rect.origin[0] - vis_slot.0 as f32,
        cand.rect.origin[1] - vis_slot.1 as f32,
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
        scissor: Some((vis_slot.0, vis_slot.1, cand.rect.size.0, cand.rect.size.1)),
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
    if ab.glass || ab.blur || ab.substrates || (item.alpha - 1.0).abs() > f32::EPSILON {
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
    precomputed: Option<ShadedKeys>,
) -> (SourceContent, Option<ShadedKeys>) {
    let can_bake = matches!(
        kind,
        ResolvedCompositeKind::Shader {
            source_region: Some(_),
            ..
        }
    );
    let limit = renderer.max_texture_dim().min(MAX_ATLAS_DIM);
    if can_bake && let Some(entry) = shaded_entry_with_key(renderer, item, input_key, limit) {
        let keys = precomputed.unwrap_or_else(|| shaded_backdrop_keys(item, entry, scale));
        return (
            SourceContent::baked_backdrop(&keys.content_hash, entry.rect.origin, item.alpha),
            Some(keys),
        );
    }
    (SourceContent::retained(&input_key), None)
}

#[inline]
fn emit_cached_backdrop_with_key(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    scale: f32,
    precomputed: Option<ShadedKeys>,
    emit: impl FnOnce(ResolvedComposite),
) -> Option<(usize, bool, Option<ShadedKeys>)> {
    let key = item.key?;
    let (source, kind, is_final) = {
        let retained = renderer.cached_layer(&key)?;
        let RetainedContent::Composite(kind) = &retained.content else {
            return None;
        };
        (
            Rc::clone(&retained.texture),
            replayed_kind(kind, item),
            matches!(retained.pixels, RetainedPixels::Final),
        )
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
    let (content, shaded_keys) =
        shaded_content_and_key(renderer, item, key, scale, &kind, precomputed);
    let z_index = item.z;
    emit(ResolvedComposite {
        z_index,
        source,
        content,
        dest: item.capture_rect.tuple(),
        scissor: Some(item.support.unwrap_or(item.visible).tuple()),
        kind,
    });
    Some((z_index, is_final, shaded_keys))
}

#[inline(never)]
fn push_cached_backdrop_with_key(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    scale: f32,
    precomputed: Option<ShadedKeys>,
    pending: &mut Vec<ResolvedComposite>,
) -> Option<(usize, bool, Option<ShadedKeys>)> {
    emit_cached_backdrop_with_key(renderer, item, scale, precomputed, |composite| {
        pending.push(composite);
    })
}

#[inline(never)]
fn push_lookup_shaded_backdrop(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    entry: ShadedEntry<'_>,
    keys: ShadedKeys,
    pending: &mut Vec<ResolvedComposite>,
) -> bool {
    let (texture, slot_rect) = {
        let Some(retained) = renderer.cached_layer(&keys.cache_key) else {
            return false;
        };
        let RetainedContent::Composite(ResolvedCompositeKind::Blit {
            source_viewport: Some(slot_rect),
            ..
        }) = &retained.content
        else {
            return false;
        };
        (Rc::clone(&retained.texture), *slot_rect)
    };
    // Keep the upstream blurred capture and its admission gate live so resuming
    // scroll or changing shader uniforms falls back to it without re-blurring.
    let _: Option<&Retained> = renderer.cached_layer(&entry.input_key);
    if let Some(gate) = renderer.gates.node(entry.node_id, NodeGate::Backdrop) {
        gate.hit(entry.input_key);
    }
    if let Some(gate) = renderer.gates.node(entry.node_id, NodeGate::BackdropShader) {
        gate.hit(keys.cache_key);
    }
    renderer.frame_stats.record_layer_cache_hit(
        &keys.cache_key,
        entry.rect.size.0,
        entry.rect.size.1,
    );
    pending.push(shaded_blit_composite(
        item.z,
        texture,
        keys.content_hash,
        entry.rect,
        item.alpha,
        slot_rect,
    ));
    true
}

fn stage_member_disjoint(items: &[PendingBackdrop<'_>], index: usize) -> bool {
    let Some(item) = items.get(index) else {
        return false;
    };
    let target = item.support.unwrap_or(item.visible);
    items.iter().enumerate().all(|(other, peer)| {
        other == index
            || target
                .intersect(peer.support.unwrap_or(peer.visible))
                .is_none()
    })
}

#[inline(never)]
fn take_cached_shader_or_input(
    renderer: &mut GpuRenderer,
    item: &PendingBackdrop<'_>,
    disjoint: bool,
    scale: f32,
    limit: u32,
    pending: &mut Vec<ResolvedComposite>,
    candidates: &mut Vec<ShadedCandidate>,
) -> bool {
    let entry = disjoint
        .then_some(item.key)
        .flatten()
        .and_then(|input_key| shaded_entry_with_key(renderer, item, input_key, limit));
    let mut computed_keys = None;
    if let Some(entry) = entry
        && renderer
            .gates
            .node(entry.node_id, NodeGate::BackdropShader)
            .is_some()
    {
        let keys = shaded_backdrop_keys(item, entry, scale);
        if push_lookup_shaded_backdrop(renderer, item, entry, keys, pending) {
            return true;
        }
        computed_keys = Some(keys);
    }
    let Some((z_index, is_final, shaded_keys)) =
        push_cached_backdrop_with_key(renderer, item, scale, computed_keys, pending)
    else {
        return false;
    };
    // A last look goes with the next landing, so nothing keeps it.
    if let Some((entry, keys)) = entry.zip(shaded_keys)
        && is_final
        && !renderer
            .effect_renderer
            .shader_cache
            .draws_in_last_look(entry.shader)
        && renderer.gates.observe_node(
            (entry.node_id, NodeGate::BackdropShader),
            keys.cache_key,
            AdmissionGate::copied_out_of_atlas,
            &mut renderer.frame_txn,
        )
    {
        candidates.push(ShadedCandidate {
            z_index,
            keys,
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
        let disjoint = stage_member_disjoint(items, index);
        let Some(item) = items.get(index) else {
            break;
        };
        if !take_cached_shader_or_input(
            renderer,
            item,
            disjoint,
            scale,
            limit,
            pass.pending,
            &mut shaded.candidates,
        ) {
            if kept != index {
                items.swap(kept, index);
                if let Some(layout) = layout.as_deref_mut() {
                    layout.swap_slots(kept, index);
                }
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
            (member.slot.0 + cand.rect.pad.0) as f32,
            (member.slot.1 + cand.rect.pad.1) as f32,
            cand.rect.size.0 as f32,
            cand.rect.size.1 as f32,
        );
        let retained = Retained::composite(
            Rc::clone(atlas),
            shaded_blit_kind(1.0, slot_rect),
            RetainedPixels::Final,
        );
        if renderer.stage_layer_insert(cand.keys.cache_key, retained, descriptor) {
            renderer
                .frame_txn
                .stage_node_admission(cand.node_id, NodeGate::BackdropShader);
            *slot_out = shaded_blit_composite(
                cand.z_index,
                Rc::clone(atlas),
                cand.keys.content_hash,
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
        .extend(shaded.candidates.iter().map(|c| c.rect.pack_size));
    let shelf_width = square_width(&shaded.sizes, limit);
    pack_sizes_into(&shaded.sizes, limit, shelf_width, &mut shaded.pack);
    shaded.pack.packer.atlases().len()
}

pub(super) fn capture_clear_op(pass: &LayerPass<'_>) -> wgpu::LoadOp<wgpu::Color> {
    match pass.load_op {
        Some(clear @ wgpu::LoadOp::Clear(_)) => clear,
        _ => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
    }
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
        let mut composite = None;
        emit_cached_backdrop_with_key(self.renderer, item, scale, None, |resolved| {
            composite = Some(resolved);
        });
        composite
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
        pass: &mut LayerPass<'_>,
        limit: u32,
        shaded: &mut ShadedBackdropScratch,
    ) {
        ensure_sorted_by_key(pass.pending, composite_z);
        let sheet_count = prepare_shaded_pack(pass.pending, limit, shaded);
        for sheet_index in 0..sheet_count {
            let Some(sheet) = shaded.pack.packer.atlases().get(sheet_index) else {
                break;
            };
            let atlas_size = sheet.padded_size(limit);
            if !self.renderer.layer_cache.fits(atlas_size.0, atlas_size.1)
                || !collect_sheet_members(
                    pass.pending,
                    &shaded.candidates,
                    &shaded.pack,
                    sheet_index,
                    atlas_size,
                    &mut shaded.members,
                )
            {
                continue;
            }
            shaded.regions.clear();
            shaded.regions.extend(shaded.members.iter().filter_map(|m| {
                let cand = shaded.candidates.get(m.candidate)?;
                Some(CaptureRegion {
                    z: cand.z_index,
                    rect: DeviceRect {
                        x: cand.rect.origin[0],
                        y: cand.rect.origin[1],
                        width: cand.rect.size.0 as f32,
                        height: cand.rect.size.1 as f32,
                    },
                    origin: [
                        (m.slot.0 + cand.rect.pad.0) as f32,
                        (m.slot.1 + cand.rect.pad.1) as f32,
                    ],
                })
            }));
            let atlas = self.acquire_transient("Backdrop Shader Cache", atlas_size.0, atlas_size.1);
            let descriptor = self.transient_descriptor(&atlas);
            if self
                .capture_regions(pass, &shaded.regions, &atlas, "Backdrop Shader Seed Pass")
                .is_err()
            {
                continue;
            }
            let batch = shaded.members.iter().filter_map(|member| {
                batch_item_for(
                    pass.pending.get(member.pending)?,
                    shaded.candidates.get(member.candidate)?,
                    member.slot,
                    atlas_size,
                )
            });
            if let Ok(RetainedPixels::Final) = self.encode_shader_atlas(
                &atlas,
                "Backdrop Shader Cache Pass",
                wgpu::LoadOp::Load,
                batch,
            ) {
                commit_shaded_sheet(
                    self.renderer,
                    pass.pending,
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
