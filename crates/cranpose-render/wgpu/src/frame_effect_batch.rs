// Shared foreground effect passes: batches blurs and runtime shaders over
// isolated layer surfaces into shared atlas passes instead of one pass per
// layer.

use std::{rc::Rc, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::{MAX_SUBSTRATES, RenderEffect, RenderHash, RuntimeShader};

use super::{
    AtlasPacker, AtlasPlacement, BatchedEffect, ChildFrame, CompositeSlot, CompositeSource,
    DeviceRect, FrameExecutor, ResolvedComposite, ResolvedCompositeKind, SurfaceRender,
    flat_children::batched_foreground_effect,
    grid_rounded_mask, layer_pixel_rect, pack_sizes_into, projected_child_composite,
    shader_layers::{
        ShaderAtlasSlot, foreground_shader_content, shader_atlas_batch_item,
        surface_effect_cache_key,
    },
    square_width,
    surface_sources::{BlurBatchScratch, BlurEmitScratch, StorageBucket},
};
use crate::{
    draw_pass::SourceContent,
    effect_renderer::{
        AtlasBlurOutput, AtlasSideWork, BlurInput, BlurRegion, BlurSpec, CompositeSampleMode,
        blur_scratch_size,
    },
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, copy_compatible},
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::admission_gate::{AdmissionGate, NodeGate},
    scenes::{LayerIndex, SceneView},
};

pub(super) struct EffectWork {
    pub(super) node: usize,
    pub(super) layer: LayerIndex,
    pub(super) child_index: usize,
    pub(super) surface: SurfaceRender,
    pub(super) frame: ChildFrame,
    pub(super) visible: DeviceRect,
    pub(super) shown: DeviceRect,
    pub(super) scale: f32,
}

pub(super) enum EffectOutcome {
    Composite(Option<ResolvedComposite>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EffectAtlasStorage {
    KeptInPlace,
    Transient,
}

pub(super) struct BlurWorkItem {
    pub(super) work_index: usize,
    pub(super) blur: BlurSpec,
    pub(super) source_region: (u32, u32, u32, u32),
    surface_size: (u32, u32),
    pub(super) scratch_size: (u32, u32),
    tail_shader: Option<Arc<RuntimeShader>>,
    cache_key: Option<(NodeId, LayerRasterCacheKey)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShaderAdmission {
    Check,
    PreAdmitted,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceRetirement {
    Keep,
    Retire,
}

pub(super) struct ShaderWorkItem {
    work_index: usize,
    shader: Arc<RuntimeShader>,
    source: Rc<OffscreenTarget>,
    source_region: Option<(f32, f32, f32, f32)>,
    source_logical_size: Option<(f32, f32)>,
    layer_pixel_rect: [f32; 4],
    dest_size: (u32, u32),
    pixels: RetainedPixels,
    cache_key: Option<(NodeId, LayerRasterCacheKey)>,
    admission: ShaderAdmission,
}

impl ShaderWorkItem {
    fn from_surface(
        work_index: usize,
        shader: &Arc<RuntimeShader>,
        surface: &SurfaceRender,
        layer_pixel_rect: [f32; 4],
        cache_key: Option<EffectCacheKey>,
        admission: ShaderAdmission,
    ) -> Self {
        Self {
            work_index,
            shader: Arc::clone(shader),
            source: Rc::clone(&surface.source.texture),
            source_region: surface.region.map(DeviceRect::tuple),
            source_logical_size: None,
            layer_pixel_rect,
            dest_size: surface.pixel_size(),
            pixels: surface.pixels.clone(),
            cache_key,
            admission,
        }
    }
}

#[derive(Clone, Copy)]
struct AtlasRetainSpec<'a> {
    atlas: &'a Rc<OffscreenTarget>,
    slot: AtlasPlacement,
    size: (u32, u32),
    storage: EffectAtlasStorage,
    admitted: Option<(NodeId, LayerRasterCacheKey)>,
    retirement: SourceRetirement,
}

struct PureBlurAtlasCtx<'a> {
    root: SceneView<'a>,
    work: &'a [EffectWork],
    source_atlas: &'a Rc<OffscreenTarget>,
    group: &'a [BlurWorkItem],
    dest_atlas: &'a Rc<OffscreenTarget>,
    dest_output: AtlasBlurOutput<'a>,
    storage: EffectAtlasStorage,
}

type EffectCacheKey = (NodeId, LayerRasterCacheKey);
pub(super) type AdmittedEffect = (usize, Option<EffectCacheKey>);
pub(super) type PackedEffectSlot = (usize, Option<EffectCacheKey>, AtlasPlacement);

#[expect(
    clippy::multiple_inherent_impl,
    reason = "foreground effect batching in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Resolves batched foreground effects for `work` in shared blur and shader
    // atlas passes, leaving unbatched or compiling entries as `None` in
    // `outcomes`.
    pub(super) fn resolve_effect_batch(
        &mut self,
        root: SceneView<'_>,
        work: &[EffectWork],
        scratch: &mut BlurBatchScratch,
        outcomes: &mut Vec<Option<EffectOutcome>>,
    ) -> Result<(), String> {
        scratch.clear();
        outcomes.clear();
        outcomes.resize_with(work.len(), || None);
        for (work_index, item) in work.iter().enumerate() {
            let (parent, child) = root.child_of(item.layer, item.child_index);
            if let Some(effect) = parent.effect(child)
                && let Some(outcome) = self.classify_effect_item(
                    work_index,
                    (root, item),
                    effect,
                    &mut scratch.blurs,
                    &mut scratch.shaders,
                )
            {
                outcomes[work_index] = Some(outcome);
            }
        }
        let result = self
            .run_foreground_blur_batches((root, work), scratch, outcomes)
            .and_then(|()| self.run_foreground_shader_batches((root, work), scratch, outcomes));
        if result.is_err() {
            outcomes.clear();
        }
        scratch.clear();
        result
    }

    fn classify_effect_item(
        &mut self,
        work_index: usize,
        (root, item): (SceneView<'_>, &EffectWork),
        effect: &RenderEffect,
        blurs: &mut Vec<BlurWorkItem>,
        shaders: &mut Vec<ShaderWorkItem>,
    ) -> Option<EffectOutcome> {
        let (_, child) = root.child_of(item.layer, item.child_index);
        let surface = &item.surface;
        let layer_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        let size = surface.pixel_size();
        if let RenderEffect::Shader { shader } = effect {
            if let Some(composite) = self.try_cached_surface_effect_composite(
                child,
                surface,
                effect,
                item.frame.snap,
                item.shown,
                item.scale,
            ) {
                return Some(EffectOutcome::Composite(Some(composite)));
            }
            let cache_key = surface_effect_cache_key(child, surface, effect, layer_rect);
            if self.should_bake_foreground_shader(surface, shader, cache_key) {
                shaders.push(ShaderWorkItem::from_surface(
                    work_index,
                    shader,
                    surface,
                    layer_rect,
                    cache_key,
                    ShaderAdmission::PreAdmitted,
                ));
                return None;
            }
        }
        if let Some(tail) = self.shader_tail_over_surface(
            (child, effect),
            surface,
            item.frame.snap,
            child.z_index,
            item.scale,
            item.shown,
        ) {
            return tail.map(|composite| EffectOutcome::Composite(Some(composite)));
        }
        if !self.effect_draws_now(effect, size) {
            let source = surface.source.clone();
            let waiting = self.finish_surface_composite((root, item), source, Some(effect));
            return Some(EffectOutcome::Composite(waiting));
        }
        if let Some(BatchedEffect::Blur(blur)) = batched_foreground_effect(effect) {
            return self.plan_blur_effect(
                work_index,
                (root, item),
                (effect, blur, None, layer_rect),
                blurs,
            );
        }
        if let Some(BatchedEffect::BlurThenShader(blur, shader)) = batched_foreground_effect(effect)
        {
            return self.plan_blur_effect(
                work_index,
                (root, item),
                (effect, blur, Some(Arc::clone(shader)), layer_rect),
                blurs,
            );
        }
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !self.can_batch_foreground_shader(surface, shader) {
            return None;
        }
        let cache_key = surface_effect_cache_key(child, surface, effect, layer_rect);
        if let Some((source, region)) = self.try_cached_effect(surface, effect, cache_key) {
            return Some(EffectOutcome::Composite(self.composite_effect_surface(
                (root, item),
                source,
                region,
            )));
        }
        shaders.push(ShaderWorkItem::from_surface(
            work_index,
            shader,
            surface,
            layer_rect,
            cache_key,
            ShaderAdmission::Check,
        ));
        None
    }

    fn plan_blur_effect(
        &mut self,
        work_index: usize,
        (root, item): (SceneView<'_>, &EffectWork),
        (effect, blur, tail_shader, layer_rect): (
            &RenderEffect,
            BlurSpec,
            Option<Arc<RuntimeShader>>,
            [f32; 4],
        ),
        blurs: &mut Vec<BlurWorkItem>,
    ) -> Option<EffectOutcome> {
        let (_, child) = root.child_of(item.layer, item.child_index);
        let surface = &item.surface;
        let surface_size = surface.pixel_size();
        let composites_tail = tail_shader.as_ref().is_some_and(|shader| {
            surface.grid_dest.is_some() && self.shader_tail_composites(child, shader, surface_size)
        });
        let cache_key = if composites_tail {
            None
        } else {
            let key = surface_effect_cache_key(child, surface, effect, layer_rect);
            if let Some((source, region)) = self.try_cached_effect(surface, effect, key) {
                return Some(EffectOutcome::Composite(self.composite_effect_surface(
                    (root, item),
                    source,
                    region,
                )));
            }
            key
        };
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
        let (texture, region) = {
            let cached = self.renderer.cached_layer(&key)?;
            (Rc::clone(&cached.texture), cached.region)
        };
        let (width, height) = surface.pixel_size();
        self.renderer
            .frame_stats
            .record_layer_cache_hit(&key, width, height);
        if let Some(gate) = self.renderer.gates.node(node_id, NodeGate::Effect) {
            gate.hit(key);
        }
        let content = surface.source.content.derived(&effect.render_hash());
        Some((CompositeSource { texture, content }, region))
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
        (root, work): (SceneView<'_>, &[EffectWork]),
        scratch: &mut BlurBatchScratch,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let single_whole =
            scratch.blurs.len() == 1 && work[scratch.blurs[0].work_index].surface.region.is_none();
        if scratch.blurs.is_empty() || single_whole {
            return Ok(());
        }
        while let Some((source_atlas, needs_region)) = scratch.next_source_group(work) {
            if scratch.group.len() >= 2 || needs_region {
                self.encode_blur_source_group((root, work), &source_atlas, scratch, outcomes)?;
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
            self.encode_blur_source_group((root, work), &atlas, scratch, outcomes)?;
        }
        Ok(())
    }

    fn encode_blur_source_group(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        source_atlas: &Rc<OffscreenTarget>,
        scratch: &mut BlurBatchScratch,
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
            self.encode_pure_blur_group((root, work), source_atlas, scratch, outcomes);
        }
        if !scratch.chain_blurs.is_empty() {
            self.encode_chain_blur_group((root, work), source_atlas, scratch, outcomes);
        }
        Ok(())
    }

    fn encode_pure_blur_group(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        source_atlas: &Rc<OffscreenTarget>,
        scratch: &mut BlurBatchScratch,
        outcomes: &mut [Option<EffectOutcome>],
    ) {
        scratch.admitted.clear();
        for &i in &scratch.pure_blurs {
            let item = &scratch.group[i];
            let decision = self.admit_effect_cache(item.cache_key, item.surface_size);
            scratch.admitted.push((i, decision));
        }
        scratch.split_admitted(self.renderer.copy_free);
        for (bucket, storage) in [
            (StorageBucket::Kept, EffectAtlasStorage::KeptInPlace),
            (StorageBucket::Transient, EffectAtlasStorage::Transient),
        ] {
            if !scratch.bucket(bucket).is_empty() {
                self.encode_pure_blur_atlas(
                    (root, work),
                    source_atlas,
                    scratch,
                    bucket,
                    storage,
                    outcomes,
                );
            }
        }
    }

    fn finish_effect_atlas_slot(
        &mut self,
        (root, entry): (SceneView<'_>, &EffectWork),
        spec: AtlasRetainSpec<'_>,
        pixels: RetainedPixels,
    ) -> EffectOutcome {
        let (parent, child) = root.child_of(entry.layer, entry.child_index);
        let effect = parent.effect(child);
        let effect_hash = effect.map_or(0, RenderEffect::render_hash);
        let content = if matches!(effect, Some(RenderEffect::Shader { .. })) {
            foreground_shader_content(
                child,
                entry.surface.source.content,
                effect_hash,
                entry.surface.grid_dest,
            )
        } else {
            entry.surface.source.content.derived(&effect_hash)
        };
        let (source, region) = self.retain_effect_from_atlas(spec, content, pixels);
        EffectOutcome::Composite(self.composite_effect_surface((root, entry), source, region))
    }

    fn encode_pure_blur_scratch_atlas(
        &mut self,
        ctx: &mut PureBlurAtlasCtx<'_>,
        members: &[PackedEffectSlot],
        scratch_slots: &[Option<AtlasPlacement>],
        atlas_spec: (usize, (u32, u32)),
        emit: &mut BlurEmitScratch,
        outcomes: &mut [Option<EffectOutcome>],
    ) {
        let (s_atlas_idx, (sw, sh)) = atlas_spec;
        let scratch = self.acquire_transient("Foreground Blur Scratch", sw, sh);
        emit.regions.clear();
        emit.pure_members.clear();
        for ((i, cache, dest_slot), scratch_slot) in
            members.iter().copied().zip(scratch_slots.iter().copied())
        {
            let Some(s_slot) = scratch_slot.filter(|s| s.atlas == s_atlas_idx) else {
                continue;
            };
            let item = &ctx.group[i];
            emit.regions.push(BlurRegion {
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
                input: BlurInput::Source,
            });
            emit.pure_members.push((i, cache, dest_slot));
        }
        if emit.regions.is_empty() {
            return;
        }
        let needs_down = emit
            .regions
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
                blurs: &emit.regions,
                averages: &[],
                blur_output: ctx.dest_output,
            },
        );
        // Keep earlier scratch-atlas slices when a destination atlas spans
        // more than one scratch pass.
        ctx.dest_output = AtlasBlurOutput::Keep(ctx.dest_atlas);
        self.recorder.record_passes(passes);
        let pass_pixels = self.retained_pixels_since(mark);
        for &(i, cache, dest_slot) in &emit.pure_members {
            let item = &ctx.group[i];
            let entry = &ctx.work[item.work_index];
            let pixels = entry.surface.pixels.with(&pass_pixels);
            let spec = AtlasRetainSpec {
                atlas: ctx.dest_atlas,
                slot: dest_slot,
                size: item.surface_size,
                storage: ctx.storage,
                admitted: cache,
                retirement: SourceRetirement::Keep,
            };
            outcomes[item.work_index] =
                Some(self.finish_effect_atlas_slot((ctx.root, entry), spec, pixels));
        }
    }

    fn pack_and_acquire_dest_atlases(
        &mut self,
        storage: EffectAtlasStorage,
        limit: u32,
        scratch: &mut BlurBatchScratch,
    ) {
        let shelf = match storage {
            EffectAtlasStorage::KeptInPlace => square_width(&scratch.dest_sizes, limit),
            EffectAtlasStorage::Transient => self
                .renderer
                .surface_atlases
                .shelf_width(&scratch.dest_sizes, limit),
        };
        pack_sizes_into(&scratch.dest_sizes, limit, shelf, &mut scratch.dest_pack);
        self.acquire_effect_atlases_into(
            &scratch.dest_pack.packer,
            limit,
            storage,
            &mut scratch.dest_atlases,
        );
    }

    fn encode_pure_blur_atlas(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        source_atlas: &Rc<OffscreenTarget>,
        scratch: &mut BlurBatchScratch,
        bucket: StorageBucket,
        storage: EffectAtlasStorage,
        outcomes: &mut [Option<EffectOutcome>],
    ) {
        let limit = self.renderer.surface_atlases.limit();
        let members_in = match bucket {
            StorageBucket::Kept => &scratch.kept_admitted,
            StorageBucket::Transient => &scratch.transient_admitted,
        };
        scratch.dest_sizes.clear();
        scratch.dest_sizes.extend(
            members_in
                .iter()
                .map(|&(i, _)| scratch.group[i].surface_size),
        );
        self.pack_and_acquire_dest_atlases(storage, limit, scratch);
        for atlas_idx in 0..scratch.dest_atlases.len() {
            scratch.collect_members(bucket, atlas_idx);
            if scratch.members.is_empty() {
                continue;
            }
            scratch.scratch_sizes.clear();
            scratch.scratch_sizes.extend(
                scratch
                    .members
                    .iter()
                    .map(|&(i, _, _)| scratch.group[i].scratch_size),
            );
            scratch.pack_scratch(limit, self.renderer.surface_atlases.blur_scratch.next());
            let dest_atlas = &scratch.dest_atlases[atlas_idx];
            let mut ctx = PureBlurAtlasCtx {
                root,
                work,
                source_atlas,
                group: &scratch.group,
                dest_atlas,
                dest_output: AtlasBlurOutput::Clear(dest_atlas),
                storage,
            };
            for (s_atlas_idx, &extent) in scratch.scratch_extents.iter().enumerate() {
                self.encode_pure_blur_scratch_atlas(
                    &mut ctx,
                    &scratch.members,
                    &scratch.scratch_pack.slots,
                    (s_atlas_idx, extent),
                    &mut scratch.emit,
                    outcomes,
                );
            }
        }
        scratch.dest_atlases.clear();
    }

    fn encode_chain_blur_group(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        source_atlas: &Rc<OffscreenTarget>,
        scratch: &mut BlurBatchScratch,
        outcomes: &mut [Option<EffectOutcome>],
    ) {
        let limit = self.renderer.surface_atlases.limit();
        scratch.scratch_sizes.clear();
        scratch.scratch_sizes.extend(
            scratch
                .chain_blurs
                .iter()
                .map(|&i| scratch.group[i].scratch_size),
        );
        scratch.pack_scratch(limit, self.renderer.surface_atlases.blur_scratch.next());
        for atlas_idx in 0..scratch.scratch_extents.len() {
            if !scratch.fill_chain_blur_slice(atlas_idx) {
                continue;
            }
            let (sw, sh) = scratch.scratch_extents[atlas_idx];
            let scratch_tex = self.acquire_transient("Foreground Chain Blur Scratch", sw, sh);
            let result = self.acquire_transient("Foreground Chain Blur Result", sw, sh);
            let group = &scratch.group;
            let emit = &scratch.emit;
            let mark = self.renderer.stand_in_mark();
            let passes = self.renderer.effect_renderer.encode_blur_atlas_passes(
                self.recorder,
                &self.renderer.device,
                source_atlas,
                &scratch_tex,
                &result,
                AtlasSideWork {
                    blurs: &emit.regions,
                    averages: &[],
                    blur_output: AtlasBlurOutput::Result,
                },
            );
            self.recorder.record_passes(passes);
            let pass_pixels = self.retained_pixels_since(mark);
            for &(i, rect) in &emit.chain_members {
                let item = &group[i];
                let entry = &work[item.work_index];
                let (_, child) = root.child_of(entry.layer, entry.child_index);
                let shader = item.tail_shader.as_ref().expect("chain blur tail shader");
                let layer_rect = layer_pixel_rect(child, entry.surface.rect, entry.surface.scale);
                let region_f = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
                let logical_size = (item.surface_size.0 as f32, item.surface_size.1 as f32);
                if let Some(dest) = entry.surface.grid_dest
                    && self.shader_tail_composites(child, shader, item.surface_size)
                    && let Some(visible) = dest.intersect(entry.shown)
                {
                    let slot = CompositeSlot {
                        z: child.z_index,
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
                        rounded_mask: grid_rounded_mask(child, entry.frame.snap, entry.scale),
                        alpha: child.alpha,
                    });
                    outcomes[item.work_index] = Some(EffectOutcome::Composite(Some(composite)));
                } else {
                    scratch.shaders.push(ShaderWorkItem {
                        work_index: item.work_index,
                        shader: Arc::clone(shader),
                        source: Rc::clone(&result),
                        source_region: Some(region_f),
                        source_logical_size: Some(logical_size),
                        layer_pixel_rect: layer_rect,
                        dest_size: item.surface_size,
                        pixels: entry.surface.pixels.with(&pass_pixels),
                        cache_key: item.cache_key,
                        admission: ShaderAdmission::Check,
                    });
                }
            }
        }
    }

    fn run_foreground_shader_batches(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        scratch: &mut BlurBatchScratch,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let needs_region = scratch.shaders.iter().any(|item| {
            item.source_region.is_some() || item.admission == ShaderAdmission::PreAdmitted
        });
        if scratch.shaders.len() < 2 && !needs_region {
            return Ok(());
        }
        scratch.admitted.clear();
        for (i, item) in scratch.shaders.iter().enumerate() {
            let decision = match item.admission {
                ShaderAdmission::PreAdmitted => item.cache_key,
                ShaderAdmission::Check => self.admit_effect_cache(item.cache_key, item.dest_size),
            };
            scratch.admitted.push((i, decision));
        }
        scratch.split_admitted(self.renderer.copy_free);
        for (bucket, storage) in [
            (StorageBucket::Kept, EffectAtlasStorage::KeptInPlace),
            (StorageBucket::Transient, EffectAtlasStorage::Transient),
        ] {
            if !scratch.bucket(bucket).is_empty() {
                self.encode_foreground_shader_atlas(
                    (root, work),
                    scratch,
                    bucket,
                    storage,
                    outcomes,
                )?;
            }
        }
        Ok(())
    }

    fn encode_foreground_shader_atlas(
        &mut self,
        (root, work): (SceneView<'_>, &[EffectWork]),
        scratch: &mut BlurBatchScratch,
        bucket: StorageBucket,
        storage: EffectAtlasStorage,
        outcomes: &mut [Option<EffectOutcome>],
    ) -> Result<(), String> {
        let limit = self.renderer.surface_atlases.limit();
        let shaders = &scratch.shaders;
        let members_in = match bucket {
            StorageBucket::Kept => &scratch.kept_admitted,
            StorageBucket::Transient => &scratch.transient_admitted,
        };
        scratch.dest_sizes.clear();
        scratch
            .dest_sizes
            .extend(members_in.iter().map(|&(i, _)| shaders[i].dest_size));
        self.pack_and_acquire_dest_atlases(storage, limit, scratch);
        for atlas_idx in 0..scratch.dest_atlases.len() {
            scratch.collect_members(bucket, atlas_idx);
            if scratch.members.is_empty() {
                continue;
            }
            let atlas = &scratch.dest_atlases[atlas_idx];
            let shaders = &scratch.shaders;
            let atlas_size = (atlas.width, atlas.height);
            let batch_items = scratch.members.iter().filter_map(|&(i, _, slot)| {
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
            });
            let pass_pixels = self.encode_shader_atlas(
                atlas,
                "Foreground Shader Atlas Pass",
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                batch_items,
            )?;
            for &(i, admitted, slot) in &scratch.members {
                let item = &shaders[i];
                let entry = &work[item.work_index];
                let pixels = item.pixels.with(&pass_pixels);
                let spec = AtlasRetainSpec {
                    atlas,
                    slot,
                    size: item.dest_size,
                    storage,
                    admitted,
                    retirement: match item.admission {
                        ShaderAdmission::PreAdmitted => SourceRetirement::Retire,
                        ShaderAdmission::Check => SourceRetirement::Keep,
                    },
                };
                outcomes[item.work_index] =
                    Some(self.finish_effect_atlas_slot((root, entry), spec, pixels));
            }
        }
        scratch.dest_atlases.clear();
        Ok(())
    }

    pub(super) fn acquire_effect_atlases_into(
        &mut self,
        packer: &AtlasPacker,
        limit: u32,
        storage: EffectAtlasStorage,
        out: &mut Vec<Rc<OffscreenTarget>>,
    ) {
        out.clear();
        out.extend(packer.atlases().iter().map(|atlas| {
            let renderer = &mut *self.renderer;
            match storage {
                EffectAtlasStorage::KeptInPlace => {
                    let size = atlas.kept_size(limit);
                    Rc::new(renderer.acquire_retained_surface(size.0, size.1))
                }
                EffectAtlasStorage::Transient => {
                    let stats = &renderer.frame_stats;
                    let atlases = &mut renderer.surface_atlases;
                    atlases.acquire(&renderer.device, atlas, limit, stats)
                }
            }
        }));
    }

    pub(super) fn stage_retained_effect(
        &mut self,
        (node_id, key): EffectCacheKey,
        retained: Retained,
        transient: Option<crate::frame_graph::FrameTextureDescriptor>,
        retirement: SourceRetirement,
    ) {
        if self.renderer.stage_layer_insert(key, retained, transient) {
            self.renderer
                .frame_txn
                .stage_node_admission(node_id, NodeGate::Effect);
            if retirement == SourceRetirement::Retire
                && let Some(src_key) = self
                    .renderer
                    .gates
                    .node(node_id, NodeGate::Source)
                    .map(|gate| gate.key())
            {
                self.renderer
                    .frame_txn
                    .stage_layer_remove(src_key, crate::layer_cache::LayerRemoval::DropSharedAtlas);
            }
        }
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
        let Some(admitted) = spec.admitted else {
            return in_atlas;
        };
        if spec.storage == EffectAtlasStorage::KeptInPlace {
            let transient = self.transient_descriptor(spec.atlas);
            let whole = spec.slot.x == 0
                && spec.slot.y == 0
                && spec.atlas.width == spec.size.0
                && spec.atlas.height == spec.size.1;
            let kept = if whole {
                Retained::surface(Rc::clone(spec.atlas), pixels)
            } else {
                Retained::surface_in(Rc::clone(spec.atlas), region, pixels)
            };
            self.stage_retained_effect(admitted, kept, transient, spec.retirement);
            return if whole { (in_atlas.0, None) } else { in_atlas };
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
        self.stage_retained_effect(
            admitted,
            Retained::surface(Rc::clone(&retained), pixels),
            None,
            spec.retirement,
        );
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
        (root, item): (SceneView<'_>, &EffectWork),
        source: CompositeSource,
        region: Option<DeviceRect>,
    ) -> Option<ResolvedComposite> {
        let (_, child) = root.child_of(item.layer, item.child_index);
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
                    child.corner_radii.is_some(),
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
