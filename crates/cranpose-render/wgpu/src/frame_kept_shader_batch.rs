// Shared atlas fills for `Offscreen` shader-only foreground layers: batches
// ready fresh fills within the frame's fill budget into one shared render pass
// per atlas instead of encoding one pass per layer.

use std::{rc::Rc, sync::Arc};

use cranpose_render_common::{graph::CachePolicy, raster_cache::LayerRasterCacheKey};
use cranpose_ui_graphics::{MAX_SUBSTRATES, RenderEffect, RuntimeShader};

use super::{
    AtlasPlacement, CompositeSlot, CompositeSource, DeviceRect, FrameExecutor, PendingBackdrop,
    Resolved, ResolvedComposite, ResolvedCompositeKind, TRANSPARENT_SOURCE,
    effect_batch::EffectAtlasStorage,
    foreground_batch::{FgNode, FgNodeKind},
    pack_sizes_into,
    shader_layers::{
        ShaderAtlasSlot, ShaderPlace, ShaderPlacement, composite_kept_shader,
        composite_shader_atlas_output, kept_shader_key, shader_atlas_batch_item,
    },
    square_width,
};
use crate::{
    collect::ChildLayer,
    draw_pass::SourceContent,
    fill_budget::Deferral,
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, UploadMode, copy_compatible},
    kept_pixels::disk_key,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
};

#[derive(Clone, Copy)]
pub(super) struct KeptShaderFill<'a> {
    key: LayerRasterCacheKey,
    pub(super) shader: &'a Arc<RuntimeShader>,
    pub(super) size: (u32, u32),
    layer_pixel_rect: [f32; 4],
    pixels: u64,
}

#[derive(Clone)]
pub(super) struct FilledShader {
    texture: Rc<OffscreenTarget>,
    region: Option<DeviceRect>,
    pixels: RetainedPixels,
}

struct ShaderOnlyCandidate {
    node_id: usize,
    key: LayerRasterCacheKey,
    fill_idx: usize,
    is_duplicate: bool,
}

#[derive(Default)]
pub(super) struct FillPlan<'a> {
    pub(super) fills: Vec<KeptShaderFill<'a>>,
    candidates: Vec<ShaderOnlyCandidate>,
    transient: smallvec::SmallVec<[usize; 16]>,
    deferred: Vec<usize>,
    planned_pixels: u64,
}

impl FillPlan<'_> {
    // Whether the level left no shader-only node to draw or record.
    pub(super) fn is_empty(&self) -> bool {
        self.fills.is_empty() && self.transient.is_empty() && self.deferred.is_empty()
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "kept shader atlas batching in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Classifies shader-only nodes at one dependency level, recording cached
    // hits and waiting placeholders immediately while collecting ready fresh
    // `Offscreen` fills so the level's surface atlas can share its pass with
    // them when room allows.
    pub(super) fn plan_shader_only_level<'a>(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'a>, &[FgNode]),
        level_ids: &[usize],
        resolved: &mut [Option<Resolved>],
        node_composites: &mut [Option<ResolvedComposite>],
        node_pixels: &mut [RetainedPixels],
    ) -> FillPlan<'a> {
        let mut plan = FillPlan::default();
        for &id in level_ids {
            if let FgNodeKind::ShaderOnly(place) = &nodes[id].kind {
                self.classify_shader_only_node(
                    id,
                    (root, &nodes[id], place),
                    resolved,
                    &mut node_composites[id],
                    &mut node_pixels[id],
                    &mut plan,
                );
            }
        }
        plan
    }

    // Completes a planned shader-only level using fills already drawn inside
    // spare space of eligible surface atlas passes, encoding any remaining
    // fills through the separate shader path before recording deferred nodes.
    // Out of line: most levels hold no shader-only node.
    #[inline(never)]
    pub(super) fn finish_shader_only_level(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'_>, &[FgNode]),
        plan: &FillPlan<'_>,
        shared_fills: &mut Vec<Option<FilledShader>>,
        (resolved, node_composites, node_pixels): (
            &mut [Option<Resolved>],
            &mut [Option<ResolvedComposite>],
            &mut [RetainedPixels],
        ),
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let mut remaining: smallvec::SmallVec<[usize; 16]> = (0..plan.fills.len())
            .filter(|&index| shared_fills.get(index).and_then(Option::as_ref).is_none())
            .collect();
        if remaining.len() >= 2 {
            if shared_fills.is_empty() {
                *shared_fills = self.encode_kept_shader_atlas(&plan.fills, blur_batch)?;
            } else {
                let rest: smallvec::SmallVec<[KeptShaderFill<'_>; 16]> =
                    remaining.iter().map(|&index| plan.fills[index]).collect();
                let encoded = self.encode_kept_shader_atlas(&rest, blur_batch)?;
                for (index, entry) in remaining.iter().copied().zip(encoded) {
                    shared_fills[index] = entry;
                }
            }
            remaining.clear();
        }
        if !shared_fills.is_empty() {
            self.record_filled_shaders(
                (root, nodes),
                &plan.candidates,
                shared_fills,
                (resolved, node_composites, node_pixels),
            );
        }
        if !remaining.is_empty() {
            self.finish_unbatched_shaders(
                (root, nodes),
                (&plan.candidates, shared_fills),
                (resolved, node_composites),
            );
        }
        if !plan.transient.is_empty() {
            self.finish_transient_shader_only(
                (root, nodes),
                &plan.transient,
                (resolved, node_composites, node_pixels),
                blur_batch,
            )?;
        }
        self.finish_deferred_shaders(root, nodes, &plan.deferred, resolved, node_composites);
        Ok(())
    }

    fn record_filled_shaders(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'_>, &[FgNode]),
        candidates: &[ShaderOnlyCandidate],
        filled: &[Option<FilledShader>],
        (resolved, node_composites, node_pixels): (
            &mut [Option<Resolved>],
            &mut [Option<ResolvedComposite>],
            &mut [RetainedPixels],
        ),
    ) {
        for candidate in candidates {
            let node = &nodes[candidate.node_id];
            let FgNodeKind::ShaderOnly(place) = &node.kind else {
                continue;
            };
            let Some(entry) = filled.get(candidate.fill_idx).and_then(Option::as_ref) else {
                continue;
            };
            if candidate.is_duplicate {
                self.renderer.frame_stats.record_layer_cache_hit(
                    &candidate.key,
                    place.size.0,
                    place.size.1,
                );
            }
            node_pixels[candidate.node_id] = entry.pixels.clone();
            let (_, child) = root.child_of(node.layer, node.child_index);
            let composite = composite_kept_shader(
                child,
                place,
                candidate.key,
                Rc::clone(&entry.texture),
                entry.region,
            );
            record_shader_only_outcome(
                node,
                composite,
                resolved,
                &mut node_composites[candidate.node_id],
            );
        }
    }

    // Out of line: few nodes are a shader alone.
    #[inline(never)]
    fn classify_shader_only_node<'a>(
        &mut self,
        id: usize,
        (root, node, place): (crate::scenes::SceneView<'a>, &FgNode, &ShaderPlace),
        resolved: &mut [Option<Resolved>],
        nested_slot: &mut Option<ResolvedComposite>,
        pixels_slot: &mut RetainedPixels,
        plan: &mut FillPlan<'a>,
    ) {
        let (parent, child) = root.child_of(node.layer, node.child_index);
        let Some(effect) = parent.effect(child) else {
            return;
        };
        let RenderEffect::Shader { shader } = effect else {
            return;
        };
        if child.cache_policy != CachePolicy::Offscreen {
            self.classify_transient_shader_only(
                id,
                (child, effect, shader, place, node),
                resolved,
                nested_slot,
                plan,
            );
            return;
        }
        let (width, height) = place.size;
        let key = kept_shader_key(effect, place);
        if let Some(cached) = self.renderer.cached_layer(&key) {
            let (pixels, texture, region) = (
                cached.pixels.clone(),
                Rc::clone(&cached.texture),
                cached.region,
            );
            self.renderer
                .frame_stats
                .record_layer_cache_hit(&key, width, height);
            *pixels_slot = pixels;
            let composite = composite_kept_shader(child, place, key, texture, region);
            record_shader_only_outcome(node, composite, resolved, nested_slot);
            return;
        }
        if !self.renderer.layer_cache.fits(width, height) {
            self.classify_transient_shader_only(
                id,
                (child, effect, shader, place, node),
                resolved,
                nested_slot,
                plan,
            );
            return;
        }
        let stored_key = disk_key(&key);
        let format = self.renderer.pipelines.composition_format;
        if self
            .renderer
            .layer_cache
            .disk
            .has_ready(stored_key, place.size, format)
            && let Some(composite) = self.restore_kept_shader(child, place, key, stored_key)
        {
            record_shader_only_outcome(node, composite, resolved, nested_slot);
            return;
        }
        let pixels = u64::from(width) * u64::from(height);
        if !self.shader_draws_or_paces(effect, shader, place.size, pixels) {
            // Lock in the waiting placeholder for top-level nodes too so a
            // pipeline finishing mid-frame waits for the next batched pass.
            let placeholder = self.shader_placeholder(child, shader, place);
            record_shader_only_outcome(node, placeholder, resolved, nested_slot);
            return;
        }
        self.plan_fresh_kept_shader(id, shader, place, key, plan);
    }

    fn plan_fresh_kept_shader<'a>(
        &mut self,
        id: usize,
        shader: &'a Arc<RuntimeShader>,
        place: &ShaderPlace,
        key: LayerRasterCacheKey,
        plan: &mut FillPlan<'a>,
    ) {
        if let Some(fill_idx) = plan.fills.iter().position(|fill| fill.key == key) {
            plan.candidates.push(ShaderOnlyCandidate {
                node_id: id,
                key,
                fill_idx,
                is_duplicate: true,
            });
            return;
        }
        let pixels = u64::from(place.size.0) * u64::from(place.size.1);
        let unique_count = u32::try_from(plan.fills.len()).unwrap_or(u32::MAX);
        if !self
            .renderer
            .layer_cache
            .fills
            .can_admit(unique_count, plan.planned_pixels, pixels)
        {
            plan.deferred.push(id);
            return;
        }
        let fill_idx = plan.fills.len();
        plan.planned_pixels = plan.planned_pixels.saturating_add(pixels);
        plan.fills.push(KeptShaderFill {
            key,
            shader,
            size: place.size,
            layer_pixel_rect: place.layer_pixel_rect,
            pixels,
        });
        plan.candidates.push(ShaderOnlyCandidate {
            node_id: id,
            key,
            fill_idx,
            is_duplicate: false,
        });
    }

    fn finish_unbatched_shaders(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'_>, &[FgNode]),
        (candidates, filled): (&[ShaderOnlyCandidate], &[Option<FilledShader>]),
        (resolved, node_composites): (&mut [Option<Resolved>], &mut [Option<ResolvedComposite>]),
    ) {
        for candidate in candidates {
            if filled
                .get(candidate.fill_idx)
                .and_then(Option::as_ref)
                .is_some()
            {
                continue;
            }
            let node = &nodes[candidate.node_id];
            let (parent, child) = root.child_of(node.layer, node.child_index);
            if let FgNodeKind::ShaderOnly(place) = &node.kind
                && let Some(effect) = parent.effect(child)
                && let RenderEffect::Shader { shader } = effect
                && let Some(composite) = self.kept_shader_output(child, effect, shader, place)
            {
                record_shader_only_outcome(
                    node,
                    composite,
                    resolved,
                    &mut node_composites[candidate.node_id],
                );
            }
        }
    }

    fn finish_deferred_shaders(
        &mut self,
        root: crate::scenes::SceneView<'_>,
        nodes: &[FgNode],
        deferred: &[usize],
        resolved: &mut [Option<Resolved>],
        node_composites: &mut [Option<ResolvedComposite>],
    ) {
        for &id in deferred {
            let node = &nodes[id];
            let FgNodeKind::ShaderOnly(place) = &node.kind else {
                continue;
            };
            let (parent, child) = root.child_of(node.layer, node.child_index);
            let Some(RenderEffect::Shader { shader }) = parent.effect(child) else {
                continue;
            };
            let pixels = u64::from(place.size.0) * u64::from(place.size.1);
            let deferral = self
                .renderer
                .layer_cache
                .fills
                .deferral(pixels)
                .unwrap_or(Deferral::NextFrame);
            let stats = &self.renderer.frame_stats;
            self.renderer.pipelines.note_deferred_fill(stats, deferral);
            let placeholder = self.shader_placeholder(child, shader, place);
            record_shader_only_outcome(node, placeholder, resolved, &mut node_composites[id]);
        }
    }

    fn resolve_transient_shader_only(
        &mut self,
        child: &ChildLayer,
        effect: &RenderEffect,
        shader: &Arc<RuntimeShader>,
        place: &ShaderPlace,
    ) -> Option<ResolvedComposite> {
        if !self.effect_draws_now(effect, place.size) {
            return self.shader_placeholder(child, shader, place);
        }
        let ShaderPlacement::Grid(dest) = place.placement else {
            return None;
        };
        let input = self.transparent_input(shader);
        let source = self
            .renderer
            .transparent_source(self.recorder, place.size, input);
        CompositeSlot {
            z: place.z,
            source: CompositeSource {
                texture: source,
                content: SourceContent::retained(&TRANSPARENT_SOURCE),
            },
            dest,
            visible: place.visible,
        }
        .shader_tail(
            child,
            shader,
            place.layer_pixel_rect,
            None,
            place.rounded_mask,
        )
        .into()
    }

    fn pack_shader_atlases(
        &mut self,
        storage: EffectAtlasStorage,
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
        fill_sizes: impl FnOnce(&mut Vec<(u32, u32)>),
    ) -> (super::surface_atlas::PackScratch, Vec<Rc<OffscreenTarget>>) {
        let limit = self.renderer.surface_atlases.limit();
        let mut sizes = std::mem::take(&mut blur_batch.dest_sizes);
        let mut pack = std::mem::take(&mut blur_batch.dest_pack);
        sizes.clear();
        fill_sizes(&mut sizes);
        let shelf_width = match storage {
            EffectAtlasStorage::KeptInPlace => square_width(&sizes, limit),
            EffectAtlasStorage::Transient => {
                self.renderer.surface_atlases.shelf_width(&sizes, limit)
            }
        };
        pack_sizes_into(&sizes, limit, shelf_width, &mut pack);
        blur_batch.dest_sizes = sizes;
        let mut atlases = std::mem::take(&mut blur_batch.dest_atlases);
        self.acquire_effect_atlases_into(&pack.packer, limit, storage, &mut atlases);
        (pack, atlases)
    }

    fn encode_kept_shader_atlas(
        &mut self,
        fills: &[KeptShaderFill<'_>],
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<Vec<Option<FilledShader>>, String> {
        let storage = if self.renderer.copy_free == UploadMode::Mapped {
            EffectAtlasStorage::KeptInPlace
        } else {
            EffectAtlasStorage::Transient
        };
        let (pack, mut atlases) = self.pack_shader_atlases(storage, blur_batch, |sizes| {
            sizes.extend(fills.iter().map(|fill| fill.size));
        });
        let mut members = std::mem::take(&mut blur_batch.kept_members);
        let mut sources = std::mem::take(&mut blur_batch.kept_sources);
        let mut results: Vec<Option<FilledShader>> = vec![None; fills.len()];
        let run = (|| -> Result<(), String> {
            for (atlas_idx, atlas) in atlases.iter().enumerate() {
                if !collect_atlas_members(&pack.slots, atlas_idx, &mut members) {
                    continue;
                }
                sources.clear();
                sources.extend(members.iter().map(|&(i, _)| {
                    let input = self.transparent_input(fills[i].shader);
                    self.renderer
                        .transparent_source(self.recorder, fills[i].size, input)
                }));
                let atlas_size = (atlas.width, atlas.height);
                let batch_items =
                    members
                        .iter()
                        .zip(sources.iter())
                        .filter_map(|(&(i, slot), source)| {
                            let fill = &fills[i];
                            shader_atlas_batch_item(
                                slot,
                                fill.size,
                                atlas_size,
                                ShaderAtlasSlot {
                                    source: source.as_ref(),
                                    shader: fill.shader.as_ref(),
                                    layer_pixel_rect: fill.layer_pixel_rect,
                                    source_region: None,
                                    source_logical_size: None,
                                },
                            )
                        });
                let held = self.encode_shader_atlas(
                    atlas,
                    "Kept Shader Atlas Pass",
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    batch_items,
                )?;
                for &(i, slot) in &members {
                    let fill = &fills[i];
                    let retained = self.retain_kept_shader_slot(atlas, slot, fill, storage, &held);
                    results[i] = Some(retained);
                }
            }
            Ok(())
        })();
        restore_shader_atlas_scratch(
            blur_batch,
            pack,
            &mut atlases,
            &mut members,
            Some(&mut sources),
        );
        run?;
        Ok(results)
    }

    pub(super) fn retain_kept_shader_slot(
        &mut self,
        atlas: &Rc<OffscreenTarget>,
        slot: AtlasPlacement,
        fill: &KeptShaderFill<'_>,
        storage: EffectAtlasStorage,
        held: &RetainedPixels,
    ) -> FilledShader {
        let (width, height) = fill.size;
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&fill.key, width, height);
        self.renderer.layer_cache.fills.spend(fill.pixels);
        let region = DeviceRect {
            x: slot.x as f32,
            y: slot.y as f32,
            width: width as f32,
            height: height as f32,
        };
        let final_pixels = held.is_final();
        let (texture, kept_region) = if storage == EffectAtlasStorage::KeptInPlace {
            let transient = self.transient_descriptor(atlas);
            self.renderer.stage_layer_insert(
                fill.key,
                Retained::surface_in(Rc::clone(atlas), region, held.clone()),
                transient,
            );
            (Rc::clone(atlas), Some(region))
        } else {
            let standalone = Rc::new(self.renderer.acquire_retained_surface(width, height));
            if copy_compatible(atlas, &standalone) {
                self.recorder.copy_texture_region(TextureRegionCopy {
                    source: atlas,
                    source_origin: [slot.x, slot.y],
                    dest: &standalone,
                    dest_origin: [0, 0],
                    size: [width, height],
                });
                self.renderer.stage_layer_insert(
                    fill.key,
                    Retained::surface(Rc::clone(&standalone), held.clone()),
                    None,
                );
                (standalone, None)
            } else {
                let transient = self.transient_descriptor(atlas);
                self.renderer.stage_layer_insert(
                    fill.key,
                    Retained::surface_in(Rc::clone(atlas), region, held.clone()),
                    transient,
                );
                (Rc::clone(atlas), Some(region))
            }
        };
        if final_pixels {
            let gpu = (&*self.renderer.device, &*self.renderer.queue);
            self.renderer.layer_cache.disk.drew(gpu, fill.key);
        }
        FilledShader {
            texture,
            region: kept_region,
            pixels: held.clone(),
        }
    }

    fn classify_transient_shader_only(
        &mut self,
        id: usize,
        (child, effect, shader, place, node): (
            &ChildLayer,
            &RenderEffect,
            &Arc<RuntimeShader>,
            &ShaderPlace,
            &FgNode,
        ),
        resolved: &mut [Option<Resolved>],
        nested_slot: &mut Option<ResolvedComposite>,
        plan: &mut FillPlan<'_>,
    ) {
        if matches!(place.placement, ShaderPlacement::Grid(_))
            && self.shader_tail_composites(child, shader, place.size)
        {
            if node.parent.is_some() {
                *nested_slot = self.resolve_transient_shader_only(child, effect, shader, place);
            }
            return;
        }
        if !self.effect_draws_now(effect, place.size) {
            let placeholder = self.shader_placeholder(child, shader, place);
            record_shader_only_outcome(node, placeholder, resolved, nested_slot);
            return;
        }
        plan.transient.push(id);
    }

    fn finish_transient_shader_only(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'_>, &[FgNode]),
        transient: &[usize],
        outputs: (
            &mut [Option<Resolved>],
            &mut [Option<ResolvedComposite>],
            &mut [RetainedPixels],
        ),
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let should_batch = transient.len() >= 2
            || transient
                .first()
                .is_some_and(|&id| nodes[id].parent.is_some());
        if !should_batch {
            return Ok(());
        }
        let (pack, mut atlases) =
            self.pack_shader_atlases(EffectAtlasStorage::Transient, blur_batch, |sizes| {
                sizes.extend(transient.iter().map(|&id| match &nodes[id].kind {
                    FgNodeKind::ShaderOnly(place) => place.size,
                    _ => (0, 0),
                }));
            });
        let mut members = std::mem::take(&mut blur_batch.kept_members);
        let mut sources = std::mem::take(&mut blur_batch.kept_sources);
        let (resolved, node_composites, node_pixels) = outputs;
        let run = (|| -> Result<(), String> {
            for (atlas_idx, atlas) in atlases.iter().enumerate() {
                if !collect_atlas_members(&pack.slots, atlas_idx, &mut members) {
                    continue;
                }
                self.encode_transient_shader_atlas_slice(
                    atlas,
                    (root, nodes, transient),
                    (&members, &mut sources),
                    (resolved, node_composites, node_pixels),
                )?;
            }
            Ok(())
        })();
        restore_shader_atlas_scratch(
            blur_batch,
            pack,
            &mut atlases,
            &mut members,
            Some(&mut sources),
        );
        run
    }

    fn encode_transient_shader_atlas_slice(
        &mut self,
        atlas: &Rc<OffscreenTarget>,
        (root, nodes, transient): (crate::scenes::SceneView<'_>, &[FgNode], &[usize]),
        (members, sources): (&[(usize, AtlasPlacement)], &mut Vec<Rc<OffscreenTarget>>),
        (resolved, node_composites, node_pixels): (
            &mut [Option<Resolved>],
            &mut [Option<ResolvedComposite>],
            &mut [RetainedPixels],
        ),
    ) -> Result<(), String> {
        sources.clear();
        sources.extend(members.iter().map(|&(i, _)| {
            let node = &nodes[transient[i]];
            let (parent, child) = root.child_of(node.layer, node.child_index);
            let FgNodeKind::ShaderOnly(place) = &node.kind else {
                unreachable!("transient list holds only ShaderOnly nodes");
            };
            let Some(RenderEffect::Shader { shader }) = parent.effect(child) else {
                unreachable!("ShaderOnly node has a shader effect");
            };
            let input = self.transparent_input(shader);
            self.renderer
                .transparent_source(self.recorder, place.size, input)
        }));
        let atlas_size = (atlas.width, atlas.height);
        let batch_items = members
            .iter()
            .zip(sources.iter())
            .filter_map(|(&(i, slot), source)| {
                let node = &nodes[transient[i]];
                let (parent, child) = root.child_of(node.layer, node.child_index);
                let FgNodeKind::ShaderOnly(place) = &node.kind else {
                    return None;
                };
                let RenderEffect::Shader { shader } = parent.effect(child)? else {
                    return None;
                };
                shader_atlas_batch_item(
                    slot,
                    place.size,
                    atlas_size,
                    ShaderAtlasSlot {
                        source: source.as_ref(),
                        shader: shader.as_ref(),
                        layer_pixel_rect: place.layer_pixel_rect,
                        source_region: None,
                        source_logical_size: None,
                    },
                )
            });
        let held = self.encode_shader_atlas(
            atlas,
            "Transient Shader Atlas Pass",
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            batch_items,
        )?;
        for &(i, slot) in members {
            let node_id = transient[i];
            let node = &nodes[node_id];
            let FgNodeKind::ShaderOnly(place) = &node.kind else {
                continue;
            };
            let (_, child) = root.child_of(node.layer, node.child_index);
            let region = DeviceRect {
                x: slot.x as f32,
                y: slot.y as f32,
                width: place.size.0 as f32,
                height: place.size.1 as f32,
            };
            node_pixels[node_id] = held.clone();
            let composite = composite_shader_atlas_output(
                child,
                place,
                SourceContent::Transient,
                Rc::clone(atlas),
                Some(region),
            );
            record_shader_only_outcome(node, composite, resolved, &mut node_composites[node_id]);
        }
        Ok(())
    }

    // Resolves standalone backdrop captures in a stage, collapsing two or more
    // independent shader backdrops that cannot draw in the parent pass into one
    // shared shader atlas pass while keeping each capture texture isolated. The
    // cache keeps the output of a heavy one, so that one draws alone.
    pub(super) fn resolve_single_backdrops(
        &mut self,
        items: &[PendingBackdrop<'_>],
        singles: &mut [Option<Rc<OffscreenTarget>>],
        scale: f32,
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
        out: &mut Vec<ResolvedComposite>,
    ) -> Result<(), String> {
        let mut batched: smallvec::SmallVec<[usize; 16]> = smallvec::SmallVec::new();
        for (index, item) in items.iter().enumerate() {
            if singles[index].is_some()
                && let RenderEffect::Shader { shader } = item.effect
                && !item.heavy
                && !item.composites_tail(shader)
                && self.shader_only_atlas_eligible(shader)
            {
                batched.push(index);
            }
        }
        if batched.len() >= 2 {
            self.encode_backdrop_shader_atlas(items, &batched, singles, blur_batch, out)?;
        }
        for (index, item) in items.iter().enumerate() {
            if let Some(capture) = singles[index].take() {
                out.push(self.resolve_captured_backdrop(item, capture, scale)?);
            }
        }
        Ok(())
    }

    fn encode_backdrop_shader_atlas(
        &mut self,
        items: &[PendingBackdrop<'_>],
        batched: &[usize],
        singles: &mut [Option<Rc<OffscreenTarget>>],
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
        out: &mut Vec<ResolvedComposite>,
    ) -> Result<(), String> {
        let (pack, mut atlases) =
            self.pack_shader_atlases(EffectAtlasStorage::Transient, blur_batch, |sizes| {
                sizes.extend(batched.iter().map(|&index| {
                    let capture = singles[index].as_ref().expect("batched backdrop capture");
                    (capture.width, capture.height)
                }));
            });
        let mut members = std::mem::take(&mut blur_batch.kept_members);
        let run = (|| -> Result<(), String> {
            for (atlas_idx, atlas) in atlases.iter().enumerate() {
                if !collect_atlas_members(&pack.slots, atlas_idx, &mut members) {
                    continue;
                }
                let atlas_size = (atlas.width, atlas.height);
                let batch_items = members.iter().filter_map(|&(i, slot)| {
                    let index = batched[i];
                    let item = &items[index];
                    let capture = singles[index].as_ref()?;
                    let RenderEffect::Shader { shader } = item.effect else {
                        return None;
                    };
                    shader_atlas_batch_item(
                        slot,
                        (capture.width, capture.height),
                        atlas_size,
                        ShaderAtlasSlot {
                            source: capture.as_ref(),
                            shader: shader.as_ref(),
                            layer_pixel_rect: item.layer_pixel_rect(),
                            source_region: None,
                            source_logical_size: None,
                        },
                    )
                });
                self.encode_shader_atlas(
                    atlas,
                    "Backdrop Shader Atlas Pass",
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    batch_items,
                )?;
                for &(i, slot) in &members {
                    let index = batched[i];
                    let Some(capture) = singles[index].take() else {
                        continue;
                    };
                    let region = (
                        slot.x as f32,
                        slot.y as f32,
                        capture.width as f32,
                        capture.height as f32,
                    );
                    out.push(super::backdrop_blit(
                        &items[index],
                        CompositeSource {
                            texture: Rc::clone(atlas),
                            content: SourceContent::Transient,
                        },
                        Some(region),
                    ));
                }
            }
            Ok(())
        })();
        restore_shader_atlas_scratch(blur_batch, pack, &mut atlases, &mut members, None);
        run
    }
}

fn collect_atlas_members(
    slots: &[Option<AtlasPlacement>],
    atlas_idx: usize,
    members: &mut Vec<(usize, AtlasPlacement)>,
) -> bool {
    members.clear();
    members.extend(
        slots
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, slot)| Some((i, slot.filter(|s| s.atlas == atlas_idx)?))),
    );
    !members.is_empty()
}

fn restore_shader_atlas_scratch(
    blur_batch: &mut super::surface_sources::BlurBatchScratch,
    pack: super::surface_atlas::PackScratch,
    atlases: &mut Vec<Rc<OffscreenTarget>>,
    members: &mut Vec<(usize, AtlasPlacement)>,
    sources: Option<&mut Vec<Rc<OffscreenTarget>>>,
) {
    if let Some(sources) = sources {
        sources.clear();
        blur_batch.kept_sources = std::mem::take(sources);
    }
    members.clear();
    atlases.clear();
    blur_batch.kept_members = std::mem::take(members);
    blur_batch.dest_atlases = std::mem::take(atlases);
    blur_batch.dest_pack = pack;
}

pub(super) fn kept_shader_composite(
    source: Rc<OffscreenTarget>,
    fill: &KeptShaderFill<'_>,
    slot: AtlasPlacement,
) -> ResolvedComposite {
    ResolvedComposite {
        z_index: 0,
        source,
        content: SourceContent::retained(&TRANSPARENT_SOURCE),
        dest: (
            slot.x as f32,
            slot.y as f32,
            fill.size.0 as f32,
            fill.size.1 as f32,
        ),
        scissor: None,
        kind: ResolvedCompositeKind::Shader {
            shader: Arc::clone(fill.shader),
            layer_pixel_rect: fill.layer_pixel_rect,
            source_region: None,
            source_logical_size: None,
            substrate_regions: [None; MAX_SUBSTRATES],
            rounded_mask: None,
            alpha: 1.0,
        },
    }
}

fn record_shader_only_outcome(
    node: &FgNode,
    composite: Option<ResolvedComposite>,
    resolved: &mut [Option<Resolved>],
    nested_slot: &mut Option<ResolvedComposite>,
) {
    if node.parent.is_some() {
        *nested_slot = composite;
    } else {
        resolved[node.child_index] = Some(Resolved::Composite(composite));
    }
}
