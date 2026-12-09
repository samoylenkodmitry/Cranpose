// Shared foreground effect passes: batches blurs and runtime shaders over
// isolated layer surfaces into shared atlas passes instead of one pass per
// layer.

use std::{rc::Rc, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::{LayerRasterCacheKey, RasterScale};
use cranpose_ui_graphics::{MAX_SUBSTRATES, Rect, RenderEffect, RenderHash, RuntimeShader};

use super::{
    AtlasPacker, AtlasPlacement, BatchedEffect, ChildFrame, CompositeSlot, CompositeSource,
    DeviceRect, FrameExecutor, ResolvedComposite, ResolvedCompositeKind, SurfaceRender,
    flat_children::batched_foreground_effect, grid_rounded_mask, layer_pixel_rect, pack_sizes,
    projected_child_composite, square_width,
};
use crate::{
    collect::ChildLayer,
    draw_pass::SourceContent,
    effect_renderer::{
        AtlasBlurOutput, AtlasSideWork, BlurRegion, BlurSpec, CompositeSampleMode, QuadPlacement,
        ShaderCompositeBatchItem, blur_scratch_size,
    },
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, UploadMode, copy_compatible},
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::admission_gate::{AdmissionGate, NodeGate},
    scenes::SceneView,
};

pub(super) struct EffectWork<'a> {
    pub(super) node: usize,
    pub(super) layer: SceneView<'a>,
    pub(super) child: &'a ChildLayer,
    pub(super) surface: SurfaceRender,
    pub(super) frame: ChildFrame,
    pub(super) visible: DeviceRect,
    pub(super) shown: DeviceRect,
    pub(super) scale: f32,
}

pub(super) enum EffectOutcome {
    Composite(Option<ResolvedComposite>),
    Fallback(SurfaceRender),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EffectAtlasStorage {
    KeptInPlace,
    Transient,
}

pub(super) struct BlurWorkItem {
    pub(super) work_index: usize,
    blur: BlurSpec,
    pub(super) source_region: (u32, u32, u32, u32),
    surface_size: (u32, u32),
    scratch_size: (u32, u32),
    tail_shader: Option<Arc<RuntimeShader>>,
    cache_key: Option<(NodeId, LayerRasterCacheKey)>,
}

struct ShaderWorkItem {
    work_index: usize,
    shader: Arc<RuntimeShader>,
    source: Rc<OffscreenTarget>,
    source_region: Option<(f32, f32, f32, f32)>,
    source_logical_size: Option<(f32, f32)>,
    layer_pixel_rect: [f32; 4],
    dest_size: (u32, u32),
    pixels: RetainedPixels,
    cache_key: Option<(NodeId, LayerRasterCacheKey)>,
}

#[derive(Clone, Copy)]
struct AtlasRetainSpec<'a> {
    atlas: &'a Rc<OffscreenTarget>,
    slot: AtlasPlacement,
    size: (u32, u32),
    storage: EffectAtlasStorage,
    admitted: Option<(NodeId, LayerRasterCacheKey)>,
}

struct PureBlurAtlasCtx<'a> {
    work: &'a [EffectWork<'a>],
    source_atlas: &'a Rc<OffscreenTarget>,
    group: &'a [BlurWorkItem],
    dest_atlas: &'a Rc<OffscreenTarget>,
    storage: EffectAtlasStorage,
}

type EffectCacheKey = (NodeId, LayerRasterCacheKey);
type AdmittedEffect = (usize, Option<EffectCacheKey>);
type PackedEffectSlot = (usize, Option<EffectCacheKey>, AtlasPlacement);

fn split_effect_storage(
    admitted: Vec<AdmittedEffect>,
    copy_free: UploadMode,
) -> [(Vec<AdmittedEffect>, EffectAtlasStorage); 2] {
    if copy_free == UploadMode::Mapped {
        let mut kept = Vec::new();
        let mut transient = Vec::new();
        for item in admitted {
            if item.1.is_some() {
                kept.push(item);
            } else {
                transient.push(item);
            }
        }
        [
            (kept, EffectAtlasStorage::KeptInPlace),
            (transient, EffectAtlasStorage::Transient),
        ]
    } else {
        [
            (Vec::new(), EffectAtlasStorage::KeptInPlace),
            (admitted, EffectAtlasStorage::Transient),
        ]
    }
}

fn atlas_effect_members(
    members_in: &[(usize, Option<EffectCacheKey>)],
    slots: &[Option<AtlasPlacement>],
    atlas_idx: usize,
) -> Vec<PackedEffectSlot> {
    let mut members = Vec::new();
    for (&(i, cache), &slot) in members_in.iter().zip(slots) {
        if let Some(slot) = slot.filter(|s| s.atlas == atlas_idx) {
            members.push((i, cache, slot));
        }
    }
    members
}

#[derive(Clone, Copy)]
pub(super) struct ShaderAtlasSlot<'a> {
    pub(super) source: &'a OffscreenTarget,
    pub(super) shader: &'a RuntimeShader,
    pub(super) layer_pixel_rect: [f32; 4],
    pub(super) source_region: Option<(f32, f32, f32, f32)>,
    pub(super) source_logical_size: Option<(f32, f32)>,
}

pub(super) fn shader_atlas_batch_item(
    slot: AtlasPlacement,
    size: (u32, u32),
    atlas_size: (u32, u32),
    spec: ShaderAtlasSlot<'_>,
) -> Option<ShaderCompositeBatchItem<'_>> {
    let dest = (slot.x as f32, slot.y as f32, size.0 as f32, size.1 as f32);
    let placement = QuadPlacement::in_target(dest, atlas_size)?;
    Some(ShaderCompositeBatchItem {
        source: spec.source,
        shader: spec.shader,
        layer_pixel_rect: spec.layer_pixel_rect,
        source_region: spec.source_region,
        source_logical_size: spec.source_logical_size,
        substrate_regions: [None; MAX_SUBSTRATES],
        rounded_mask: None,
        alpha: 1.0,
        scissor: Some((slot.x, slot.y, size.0, size.1)),
        dest_viewport: dest,
        placement,
    })
}

fn effect_cache_key(
    child: &ChildLayer,
    surface: &SurfaceRender,
    effect: &RenderEffect,
    layer_rect: [f32; 4],
) -> Option<(NodeId, LayerRasterCacheKey)> {
    let (input, node_id) = surface.source.content.retained_hash().zip(child.node_id)?;
    let [x, y, width, height] = layer_rect;
    let key = LayerRasterCacheKey::layer_effect(
        Some(node_id),
        input,
        effect.render_hash(),
        Rect {
            x,
            y,
            width,
            height,
        },
        surface.pixel_size(),
        RasterScale::from_scale(surface.scale),
    );
    Some((node_id, key))
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "foreground effect batching in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Resolves batched foreground effects for `work` in shared blur and shader
    // atlas passes, leaving unbatched or compiling entries as fallbacks.
    pub(super) fn resolve_effect_batch(
        &mut self,
        work: Vec<EffectWork<'_>>,
    ) -> Result<Vec<(usize, EffectOutcome)>, String> {
        let mut outcomes: Vec<Option<EffectOutcome>> =
            std::iter::repeat_with(|| None).take(work.len()).collect();
        let mut scratch = std::mem::take(&mut self.renderer.pass_scratch.blur_batch);
        scratch.clear();
        let mut shaders: Vec<ShaderWorkItem> = Vec::new();
        for (work_index, item) in work.iter().enumerate() {
            if let Some(effect) = item.child.effect.as_ref()
                && let Some(outcome) = self.classify_effect_item(
                    work_index,
                    item,
                    effect,
                    &mut scratch.blurs,
                    &mut shaders,
                )
            {
                outcomes[work_index] = Some(outcome);
            }
        }
        let blur_result =
            self.run_foreground_blur_batches(&work, &mut scratch, &mut shaders, &mut outcomes);
        scratch.clear();
        self.renderer.pass_scratch.blur_batch = scratch;
        blur_result?;
        self.run_foreground_shader_batches(&work, &shaders, &mut outcomes)?;

        Ok(work
            .into_iter()
            .zip(outcomes)
            .map(|(item, outcome)| {
                let outcome = outcome.unwrap_or(EffectOutcome::Fallback(item.surface));
                (item.node, outcome)
            })
            .collect())
    }

    fn classify_effect_item(
        &mut self,
        work_index: usize,
        item: &EffectWork<'_>,
        effect: &RenderEffect,
        blurs: &mut Vec<BlurWorkItem>,
        shaders: &mut Vec<ShaderWorkItem>,
    ) -> Option<EffectOutcome> {
        let surface = &item.surface;
        if let Some(tail) = self.shader_tail_over_surface(
            item.child,
            surface,
            item.frame.snap,
            item.child.z_index,
            item.scale,
            item.shown,
        ) {
            return tail.map(|composite| EffectOutcome::Composite(Some(composite)));
        }
        let layer_rect = layer_pixel_rect(item.child, surface.rect, surface.scale);
        let size = surface.pixel_size();
        if !self.effect_draws_now(effect, layer_rect, size) {
            let source = surface.source.clone();
            let waiting = self.finish_surface_composite(item, source, Some(effect));
            return Some(EffectOutcome::Composite(waiting));
        }
        if let Some(BatchedEffect::Blur(blur)) = batched_foreground_effect(effect) {
            return self.plan_blur_effect(
                work_index,
                item,
                (effect, blur, None, layer_rect),
                blurs,
            );
        }
        if let Some(BatchedEffect::BlurThenShader(blur, shader)) = batched_foreground_effect(effect)
        {
            return self.plan_blur_effect(
                work_index,
                item,
                (effect, blur, Some(Arc::clone(shader)), layer_rect),
                blurs,
            );
        }
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !shader.substrates().is_empty()
            || (surface.region.is_some() && !shader.batched_source())
            || !self
                .renderer
                .effect_renderer
                .shader_cache
                .position_independent(shader)
        {
            return None;
        }
        let cache_key = effect_cache_key(item.child, surface, effect, layer_rect);
        if let Some((source, region)) = self.try_cached_effect(surface, effect, cache_key) {
            return Some(EffectOutcome::Composite(
                self.composite_effect_surface(item, source, region),
            ));
        }
        shaders.push(ShaderWorkItem {
            work_index,
            shader: Arc::clone(shader),
            source: Rc::clone(&surface.source.texture),
            source_region: surface.region.map(DeviceRect::tuple),
            source_logical_size: None,
            layer_pixel_rect: layer_rect,
            dest_size: size,
            pixels: surface.pixels.clone(),
            cache_key,
        });
        None
    }

    fn plan_blur_effect(
        &mut self,
        work_index: usize,
        item: &EffectWork<'_>,
        (effect, blur, tail_shader, layer_rect): (
            &RenderEffect,
            BlurSpec,
            Option<Arc<RuntimeShader>>,
            [f32; 4],
        ),
        blurs: &mut Vec<BlurWorkItem>,
    ) -> Option<EffectOutcome> {
        let surface = &item.surface;
        let composites_tail = tail_shader.as_ref().is_some_and(|shader| {
            surface.grid_dest.is_some() && self.shader_tail_composites(item.child, shader)
        });
        let cache_key = if composites_tail {
            None
        } else {
            let key = effect_cache_key(item.child, surface, effect, layer_rect);
            if let Some((source, region)) = self.try_cached_effect(surface, effect, key) {
                return Some(EffectOutcome::Composite(
                    self.composite_effect_surface(item, source, region),
                ));
            }
            key
        };
        let surface_size = surface.pixel_size();
        blurs.push(BlurWorkItem {
            work_index,
            blur,
            source_region: surface.source_rect(),
            surface_size,
            scratch_size: blur_scratch_size(
                blur.radius_x,
                blur.radius_y,
                surface_size.0,
                surface_size.1,
            ),
            tail_shader,
            cache_key,
        });
        None
    }

    fn try_cached_effect(
        &mut self,
        surface: &SurfaceRender,
        effect: &RenderEffect,
        cache_key: Option<(NodeId, LayerRasterCacheKey)>,
    ) -> Option<(CompositeSource, Option<DeviceRect>)> {
        let (node_id, key) = cache_key?;
        let cached = self.renderer.cached_layer(&key)?;
        let (width, height) = surface.pixel_size();
        self.renderer
            .frame_stats
            .record_layer_cache_hit(&key, width, height);
        if let Some(gate) = self.renderer.gates.node(node_id, NodeGate::Effect) {
            gate.hit(key);
        }
        let content = surface.source.content.derived(&effect.render_hash());
        Some((
            CompositeSource {
                texture: cached.texture,
                content,
            },
            cached.region,
        ))
    }

    fn admit_effect_cache(
        &mut self,
        cache_key: Option<(NodeId, LayerRasterCacheKey)>,
        (width, height): (u32, u32),
    ) -> Option<(NodeId, LayerRasterCacheKey)> {
        let (node_id, key) = cache_key?;
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&key, width, height);
        let admits = self.renderer.gates.observe_node(
            (node_id, NodeGate::Effect),
            key,
            AdmissionGate::copied,
            &mut self.renderer.frame_txn,
        );
        (admits && self.renderer.layer_cache.fits(width, height)).then_some((node_id, key))
    }

    fn run_foreground_blur_batches(
        &mut self,
        work: &[EffectWork<'_>],
        scratch: &mut super::surface_sources::BlurBatchScratch,
        shaders: &mut Vec<ShaderWorkItem>,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let single_whole =
            scratch.blurs.len() == 1 && work[scratch.blurs[0].work_index].surface.region.is_none();
        if scratch.blurs.is_empty() || single_whole {
            return Ok(());
        }
        while let Some((source_atlas, needs_region)) = scratch.next_source_group(work) {
            if scratch.group.len() >= 2 || needs_region {
                self.encode_blur_source_group(work, &source_atlas, scratch, shaders, outcomes)?;
            } else if !scratch.blurs.is_empty() || !scratch.singletons.is_empty() {
                scratch.singletons.extend(scratch.group.drain(..).map(Some));
            }
        }
        if scratch.singletons.len() < 2 {
            return Ok(());
        }
        let singletons = &scratch.singletons;
        self.pack_standalone_sources(
            singletons.len(),
            |index| {
                let item = singletons[index].as_ref().expect("standalone blur slot");
                (
                    &work[item.work_index].surface.source.texture,
                    (item.source_region.2, item.source_region.3),
                )
            },
            &mut scratch.packing,
        );
        for atlas_index in 0..scratch.packing.atlases.len() {
            let atlas = scratch.take_packed_group(atlas_index);
            self.encode_blur_source_group(work, &atlas, scratch, shaders, outcomes)?;
        }
        Ok(())
    }

    fn encode_blur_source_group(
        &mut self,
        work: &[EffectWork<'_>],
        source_atlas: &Rc<OffscreenTarget>,
        scratch: &mut super::surface_sources::BlurBatchScratch,
        shaders: &mut Vec<ShaderWorkItem>,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        scratch.pure_blurs.clear();
        scratch.chain_blurs.clear();
        for (idx, item) in scratch.group.iter().enumerate() {
            if item.tail_shader.is_some() {
                scratch.chain_blurs.push(idx);
            } else {
                scratch.pure_blurs.push(idx);
            }
        }
        if !scratch.pure_blurs.is_empty() {
            self.encode_pure_blur_group(
                work,
                source_atlas,
                &scratch.group,
                &scratch.pure_blurs,
                outcomes,
            )?;
        }
        if !scratch.chain_blurs.is_empty() {
            self.encode_chain_blur_group(
                work,
                source_atlas,
                &scratch.group,
                &scratch.chain_blurs,
                shaders,
                outcomes,
            )?;
        }
        Ok(())
    }

    fn encode_pure_blur_group(
        &mut self,
        work: &[EffectWork<'_>],
        source_atlas: &Rc<OffscreenTarget>,
        group: &[BlurWorkItem],
        indices: &[usize],
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let admitted: Vec<(usize, Option<(NodeId, LayerRasterCacheKey)>)> = indices
            .iter()
            .map(|&i| {
                let decision = self.admit_effect_cache(group[i].cache_key, group[i].surface_size);
                (i, decision)
            })
            .collect();
        for (sub, storage) in split_effect_storage(admitted, self.renderer.copy_free) {
            if !sub.is_empty() {
                self.encode_pure_blur_atlas(work, source_atlas, group, &sub, storage, outcomes)?;
            }
        }
        Ok(())
    }

    pub(super) fn encode_shader_atlas(
        &mut self,
        atlas: &OffscreenTarget,
        label: &'static str,
        items: &[ShaderCompositeBatchItem<'_>],
    ) -> Result<RetainedPixels, String> {
        let mark = self.renderer.stand_in_mark();
        let passes = self.renderer.effect_renderer.encode_shader_atlas_pass(
            self.recorder,
            &self.renderer.device,
            atlas,
            label,
            items,
        )?;
        self.recorder.record_passes(passes);
        Ok(self.retained_pixels_since(mark))
    }

    fn finish_effect_atlas_slot(
        &mut self,
        entry: &EffectWork<'_>,
        spec: AtlasRetainSpec<'_>,
        pixels: RetainedPixels,
    ) -> EffectOutcome {
        let effect_hash = entry
            .child
            .effect
            .as_ref()
            .map_or(0, RenderEffect::render_hash);
        let content = entry.surface.source.content.derived(&effect_hash);
        let (source, region) = self.retain_effect_from_atlas(spec, content, pixels);
        EffectOutcome::Composite(self.composite_effect_surface(entry, source, region))
    }

    fn encode_pure_blur_scratch_atlas(
        &mut self,
        ctx: &PureBlurAtlasCtx<'_>,
        members: &[PackedEffectSlot],
        scratch_slots: &[Option<AtlasPlacement>],
        s_atlas_idx: usize,
        scratch_size: (u32, u32),
        outcomes: &mut [Option<EffectOutcome>],
    ) {
        let (sw, sh) = scratch_size;
        let scratch = self.acquire_transient("Foreground Blur Scratch", sw, sh);
        let mut regions = Vec::new();
        let mut batch_members = Vec::new();
        for ((i, cache, dest_slot), scratch_slot) in
            members.iter().copied().zip(scratch_slots.iter().copied())
        {
            let Some(s_slot) = scratch_slot.filter(|s| s.atlas == s_atlas_idx) else {
                continue;
            };
            let item = &ctx.group[i];
            regions.push(BlurRegion {
                source: item.source_region,
                scratch: (s_slot.x, s_slot.y, item.scratch_size.0, item.scratch_size.1),
                dest: (
                    dest_slot.x,
                    dest_slot.y,
                    item.surface_size.0,
                    item.surface_size.1,
                ),
                blur: item.blur,
                read: None,
            });
            batch_members.push((i, cache, dest_slot));
        }
        if regions.is_empty() {
            return;
        }
        let needs_down = regions
            .iter()
            .any(|r| r.scratch.2 < r.source.2 || r.scratch.3 < r.source.3);
        let down = needs_down.then(|| self.acquire_transient("Foreground Blur Downsample", sw, sh));
        let result_target = down.as_deref().unwrap_or_else(|| ctx.source_atlas.as_ref());
        let mark = self.renderer.stand_in_mark();
        let passes = self.renderer.effect_renderer.encode_blur_atlas_passes(
            self.recorder,
            &self.renderer.device,
            ctx.source_atlas,
            &scratch,
            result_target,
            AtlasSideWork {
                blurs: &regions,
                averages: &[],
                blur_output: AtlasBlurOutput::Clear(ctx.dest_atlas),
            },
        );
        self.recorder.record_passes(passes);
        let pass_pixels = self.retained_pixels_since(mark);
        for (i, admitted, dest_slot) in batch_members {
            let item = &ctx.group[i];
            let entry = &ctx.work[item.work_index];
            let pixels = entry.surface.pixels.with(&pass_pixels);
            let spec = AtlasRetainSpec {
                atlas: ctx.dest_atlas,
                slot: dest_slot,
                size: item.surface_size,
                storage: ctx.storage,
                admitted,
            };
            outcomes[item.work_index] = Some(self.finish_effect_atlas_slot(entry, spec, pixels));
        }
    }

    fn encode_pure_blur_atlas(
        &mut self,
        work: &[EffectWork<'_>],
        source_atlas: &Rc<OffscreenTarget>,
        group: &[BlurWorkItem],
        members_in: &[(usize, Option<(NodeId, LayerRasterCacheKey)>)],
        storage: EffectAtlasStorage,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let limit = self.renderer.surface_atlases.limit();
        let dest_sizes: Vec<(u32, u32)> = members_in
            .iter()
            .map(|&(i, _)| group[i].surface_size)
            .collect();
        let dest_shelf = match storage {
            EffectAtlasStorage::KeptInPlace => square_width(&dest_sizes, limit),
            EffectAtlasStorage::Transient => self
                .renderer
                .surface_atlases
                .shelf_width(&dest_sizes, limit),
        };
        let (dest_packer, dest_slots) = pack_sizes(&dest_sizes, limit, dest_shelf);
        let dest_atlases = self.acquire_effect_atlases(&dest_packer, limit, storage);

        for (atlas_idx, dest_atlas) in dest_atlases.iter().enumerate() {
            let members = atlas_effect_members(members_in, &dest_slots, atlas_idx);
            if members.is_empty() {
                continue;
            }
            let scratch_sizes: Vec<(u32, u32)> = members
                .iter()
                .map(|&(i, _, _)| group[i].scratch_size)
                .collect();
            let scratch_shelf = square_width(&scratch_sizes, limit);
            let (scratch_packer, scratch_slots) = pack_sizes(&scratch_sizes, limit, scratch_shelf);
            let ctx = PureBlurAtlasCtx {
                work,
                source_atlas,
                group,
                dest_atlas,
                storage,
            };
            for (s_atlas_idx, s_atlas) in scratch_packer.atlases().iter().enumerate() {
                self.encode_pure_blur_scratch_atlas(
                    &ctx,
                    &members,
                    &scratch_slots,
                    s_atlas_idx,
                    s_atlas.padded_size(limit),
                    outcomes,
                );
            }
        }
        Ok(())
    }

    fn encode_chain_blur_group(
        &mut self,
        work: &[EffectWork<'_>],
        source_atlas: &Rc<OffscreenTarget>,
        group: &[BlurWorkItem],
        indices: &[usize],
        shaders: &mut Vec<ShaderWorkItem>,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let limit = self.renderer.surface_atlases.limit();
        let sizes: Vec<(u32, u32)> = indices.iter().map(|&i| group[i].scratch_size).collect();
        let (packer, slots) = pack_sizes(&sizes, limit, square_width(&sizes, limit));
        for (atlas_idx, atlas_spec) in packer.atlases().iter().enumerate() {
            let (sw, sh) = atlas_spec.padded_size(limit);
            let scratch = self.acquire_transient("Foreground Chain Blur Scratch", sw, sh);
            let result = self.acquire_transient("Foreground Chain Blur Result", sw, sh);
            let mut regions = Vec::new();
            let mut batch_members = Vec::new();
            for (&i, slot) in indices.iter().zip(slots.iter().copied()) {
                let Some(slot) = slot.filter(|s| s.atlas == atlas_idx) else {
                    continue;
                };
                let item = &group[i];
                let rect = (slot.x, slot.y, item.scratch_size.0, item.scratch_size.1);
                regions.push(BlurRegion {
                    source: item.source_region,
                    scratch: rect,
                    dest: rect,
                    blur: item.blur,
                    read: None,
                });
                batch_members.push((i, rect));
            }
            if regions.is_empty() {
                continue;
            }
            let mark = self.renderer.stand_in_mark();
            let passes = self.renderer.effect_renderer.encode_blur_atlas_passes(
                self.recorder,
                &self.renderer.device,
                source_atlas,
                &scratch,
                &result,
                AtlasSideWork {
                    blurs: &regions,
                    averages: &[],
                    blur_output: AtlasBlurOutput::Result,
                },
            );
            self.recorder.record_passes(passes);
            let pass_pixels = self.retained_pixels_since(mark);
            for (i, rect) in batch_members {
                let item = &group[i];
                let entry = &work[item.work_index];
                let shader = item.tail_shader.as_ref().expect("chain blur tail shader");
                let layer_rect =
                    layer_pixel_rect(entry.child, entry.surface.rect, entry.surface.scale);
                let region_f = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
                let logical_size = (item.surface_size.0 as f32, item.surface_size.1 as f32);
                if let Some(dest) = entry.surface.grid_dest
                    && self.shader_tail_composites(entry.child, shader)
                    && let Some(visible) = dest.intersect(entry.shown)
                {
                    let slot = CompositeSlot {
                        z: entry.child.z_index,
                        source: CompositeSource {
                            texture: Rc::clone(&result),
                            content: SourceContent::Transient,
                        },
                        dest,
                        visible,
                    };
                    let composite = slot.composite(ResolvedCompositeKind::Shader {
                        shader: Arc::clone(shader),
                        layer_pixel_rect: layer_rect,
                        source_region: Some(region_f),
                        source_logical_size: Some(logical_size),
                        substrate_regions: [None; MAX_SUBSTRATES],
                        rounded_mask: grid_rounded_mask(entry.child, entry.frame.snap, entry.scale),
                        alpha: entry.child.alpha,
                    });
                    outcomes[item.work_index] = Some(EffectOutcome::Composite(Some(composite)));
                } else {
                    shaders.push(ShaderWorkItem {
                        work_index: item.work_index,
                        shader: Arc::clone(shader),
                        source: Rc::clone(&result),
                        source_region: Some(region_f),
                        source_logical_size: Some(logical_size),
                        layer_pixel_rect: layer_rect,
                        dest_size: item.surface_size,
                        pixels: entry.surface.pixels.with(&pass_pixels),
                        cache_key: item.cache_key,
                    });
                }
            }
        }
        Ok(())
    }

    fn run_foreground_shader_batches(
        &mut self,
        work: &[EffectWork<'_>],
        shaders: &[ShaderWorkItem],
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let needs_region = shaders.iter().any(|item| item.source_region.is_some());
        if shaders.len() < 2 && !needs_region {
            return Ok(());
        }
        let admitted: Vec<(usize, Option<(NodeId, LayerRasterCacheKey)>)> = shaders
            .iter()
            .enumerate()
            .map(|(i, item)| (i, self.admit_effect_cache(item.cache_key, item.dest_size)))
            .collect();
        for (members, storage) in split_effect_storage(admitted, self.renderer.copy_free) {
            if !members.is_empty() {
                self.encode_foreground_shader_atlas(work, shaders, &members, storage, outcomes)?;
            }
        }
        Ok(())
    }

    fn encode_foreground_shader_atlas(
        &mut self,
        work: &[EffectWork<'_>],
        shaders: &[ShaderWorkItem],
        members_in: &[(usize, Option<(NodeId, LayerRasterCacheKey)>)],
        storage: EffectAtlasStorage,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let limit = self.renderer.surface_atlases.limit();
        let sizes: Vec<(u32, u32)> = members_in
            .iter()
            .map(|&(i, _)| shaders[i].dest_size)
            .collect();
        let shelf = match storage {
            EffectAtlasStorage::KeptInPlace => square_width(&sizes, limit),
            EffectAtlasStorage::Transient => {
                self.renderer.surface_atlases.shelf_width(&sizes, limit)
            }
        };
        let (packer, slots) = pack_sizes(&sizes, limit, shelf);
        let atlases = self.acquire_effect_atlases(&packer, limit, storage);

        for (atlas_idx, atlas) in atlases.iter().enumerate() {
            let members = atlas_effect_members(members_in, &slots, atlas_idx);
            if members.is_empty() {
                continue;
            }
            let atlas_size = (atlas.width, atlas.height);
            let batch_items: Vec<ShaderCompositeBatchItem<'_>> = members
                .iter()
                .filter_map(|&(i, _, slot)| {
                    let item = &shaders[i];
                    shader_atlas_batch_item(
                        slot,
                        item.dest_size,
                        atlas_size,
                        ShaderAtlasSlot {
                            source: item.source.as_ref(),
                            shader: item.shader.as_ref(),
                            layer_pixel_rect: item.layer_pixel_rect,
                            source_region: item.source_region,
                            source_logical_size: item.source_logical_size,
                        },
                    )
                })
                .collect();
            let pass_pixels =
                self.encode_shader_atlas(atlas, "Foreground Shader Atlas Pass", &batch_items)?;
            for (i, admitted, slot) in members {
                let item = &shaders[i];
                let entry = &work[item.work_index];
                let pixels = item.pixels.with(&pass_pixels);
                let spec = AtlasRetainSpec {
                    atlas,
                    slot,
                    size: item.dest_size,
                    storage,
                    admitted,
                };
                outcomes[item.work_index] =
                    Some(self.finish_effect_atlas_slot(entry, spec, pixels));
            }
        }
        Ok(())
    }

    pub(super) fn acquire_effect_atlases(
        &mut self,
        packer: &AtlasPacker,
        limit: u32,
        storage: EffectAtlasStorage,
    ) -> Vec<Rc<OffscreenTarget>> {
        packer
            .atlases()
            .iter()
            .map(|atlas| {
                let renderer = &mut *self.renderer;
                match storage {
                    EffectAtlasStorage::KeptInPlace => {
                        let size = atlas.padded_size(limit);
                        Rc::new(renderer.acquire_retained_surface(size.0, size.1))
                    }
                    EffectAtlasStorage::Transient => {
                        let stats = &renderer.frame_stats;
                        let atlases = &mut renderer.surface_atlases;
                        atlases.acquire(&renderer.device, atlas, limit, stats)
                    }
                }
            })
            .collect()
    }

    fn retain_effect_from_atlas(
        &mut self,
        spec: AtlasRetainSpec<'_>,
        content: SourceContent,
        pixels: RetainedPixels,
    ) -> (CompositeSource, Option<DeviceRect>) {
        let region = DeviceRect {
            x: spec.slot.x as f32,
            y: spec.slot.y as f32,
            width: spec.size.0 as f32,
            height: spec.size.1 as f32,
        };
        let in_atlas = (
            CompositeSource {
                texture: Rc::clone(spec.atlas),
                content,
            },
            Some(region),
        );
        let Some((node_id, key)) = spec.admitted else {
            return in_atlas;
        };
        if spec.storage == EffectAtlasStorage::KeptInPlace {
            let transient = self.transient_descriptor(spec.atlas);
            if self.renderer.stage_layer_insert(
                key,
                Retained::surface_in(Rc::clone(spec.atlas), region, pixels),
                transient,
            ) {
                self.renderer
                    .frame_txn
                    .stage_node_admission(node_id, NodeGate::Effect);
            }
            return in_atlas;
        }
        let retained = Rc::new(
            self.renderer
                .acquire_retained_surface(spec.size.0, spec.size.1),
        );
        if !copy_compatible(spec.atlas, &retained) {
            return in_atlas;
        }
        self.recorder.copy_texture_region(TextureRegionCopy {
            source: spec.atlas,
            source_origin: [spec.slot.x, spec.slot.y],
            dest: &retained,
            dest_origin: [0, 0],
            size: [spec.size.0, spec.size.1],
        });
        if self.renderer.stage_layer_insert(
            key,
            Retained::surface(Rc::clone(&retained), pixels),
            None,
        ) {
            self.renderer
                .frame_txn
                .stage_node_admission(node_id, NodeGate::Effect);
        }
        (
            CompositeSource {
                texture: retained,
                content,
            },
            None,
        )
    }

    pub(super) fn composite_effect_surface(
        &mut self,
        item: &EffectWork<'_>,
        source: CompositeSource,
        region: Option<DeviceRect>,
    ) -> Option<ResolvedComposite> {
        let child = item.child;
        let z = child.z_index;
        match item.surface.grid_dest {
            Some(dest) => Some(
                CompositeSlot {
                    z,
                    source,
                    dest,
                    visible: dest.intersect(item.shown).unwrap_or(item.visible),
                }
                .grid_child(child, region, item.frame.snap, item.scale),
            ),
            None => {
                self.renderer.effect_renderer.prefetch_later_composite(
                    &self.renderer.device,
                    child.blend_mode,
                    CompositeSampleMode::Nearest,
                    child.rounded_clip.is_some(),
                );
                let surface = SurfaceRender {
                    source: source.clone(),
                    rect: item.surface.rect,
                    scale: item.surface.scale,
                    grid_dest: None,
                    region,
                    pixels: item.surface.pixels.clone(),
                    flat: item.surface.flat,
                };
                projected_child_composite(
                    child,
                    z,
                    source,
                    &surface,
                    item.frame.snap,
                    item.scale,
                    item.shown,
                )
            }
        }
    }
}
