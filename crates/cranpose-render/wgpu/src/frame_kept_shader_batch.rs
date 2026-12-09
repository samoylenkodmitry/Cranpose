// Shared atlas fills for `Offscreen` shader-only foreground layers: batches
// ready fresh fills within the frame's fill budget into one shared render pass
// per atlas instead of encoding one pass per layer.

use std::{rc::Rc, sync::Arc};

use cranpose_render_common::{graph::CachePolicy, raster_cache::LayerRasterCacheKey};
use cranpose_ui_graphics::{RenderEffect, RuntimeShader};

use super::{
    AtlasPlacement, CompositeSlot, CompositeSource, DeviceRect, FrameExecutor, Resolved,
    ResolvedComposite, TRANSPARENT_SOURCE,
    effect_batch::{EffectAtlasStorage, ShaderAtlasSlot, shader_atlas_batch_item},
    foreground_batch::{FgNode, FgNodeKind},
    pack_sizes_into,
    shader_layers::{ShaderPlace, ShaderPlacement, composite_kept_shader, kept_shader_key},
    square_width,
};
use crate::{
    collect::ChildLayer,
    draw_pass::SourceContent,
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, UploadMode, copy_compatible},
    kept_pixels::disk_key,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
};

struct KeptShaderFill<'a> {
    key: LayerRasterCacheKey,
    shader: &'a Arc<RuntimeShader>,
    size: (u32, u32),
    layer_pixel_rect: [f32; 4],
    pixels: u64,
}

#[derive(Clone)]
struct FilledShader {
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
struct FillPlan<'a> {
    fills: Vec<KeptShaderFill<'a>>,
    candidates: Vec<ShaderOnlyCandidate>,
    planned_pixels: u64,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "kept shader atlas batching in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Resolves every shader-only node at one dependency level, batching ready
    // fresh `Offscreen` fills into shared atlas passes.
    pub(super) fn resolve_shader_only_level(
        &mut self,
        (root, nodes): (crate::scenes::SceneView<'_>, &[FgNode]),
        level_ids: &[usize],
        resolved: &mut [Option<Resolved>],
        node_composites: &mut [Option<ResolvedComposite>],
        node_pixels: &mut [RetainedPixels],
    ) -> Result<(), String> {
        let mut plan = FillPlan::default();
        for &id in level_ids {
            self.classify_shader_only_node(
                id,
                (root, &nodes[id]),
                resolved,
                &mut node_composites[id],
                &mut node_pixels[id],
                &mut plan,
            );
        }

        if plan.fills.len() < 2 {
            self.finish_unbatched_nested_shaders(root, nodes, &plan.candidates, node_composites);
            return Ok(());
        }

        let filled = self.encode_kept_shader_atlas(&plan.fills)?;
        for candidate in plan.candidates {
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
        Ok(())
    }

    fn classify_shader_only_node<'a>(
        &mut self,
        id: usize,
        (root, node): (crate::scenes::SceneView<'a>, &FgNode),
        resolved: &mut [Option<Resolved>],
        nested_slot: &mut Option<ResolvedComposite>,
        pixels_slot: &mut RetainedPixels,
        plan: &mut FillPlan<'a>,
    ) {
        let FgNodeKind::ShaderOnly(place) = &node.kind else {
            return;
        };
        let (_, child) = root.child_of(node.layer, node.child_index);
        let Some(effect) = child.effect.as_ref() else {
            return;
        };
        let RenderEffect::Shader { shader } = effect else {
            return;
        };
        if child.cache_policy != CachePolicy::Offscreen {
            if node.parent.is_some() {
                *nested_slot = self.resolve_transient_shader_only(child, effect, shader, place);
            }
            return;
        }
        let (width, height) = place.size;
        let key = kept_shader_key(effect, place);
        if let Some(cached) = self.renderer.cached_layer(&key) {
            self.renderer
                .frame_stats
                .record_layer_cache_hit(&key, width, height);
            *pixels_slot = cached.pixels;
            let composite = composite_kept_shader(child, place, key, cached.texture, cached.region);
            record_shader_only_outcome(node, composite, resolved, nested_slot);
            return;
        }
        if !self.renderer.layer_cache.fits(width, height) {
            if node.parent.is_some() {
                *nested_slot = self.resolve_transient_shader_only(child, effect, shader, place);
            }
            return;
        }
        let stored_key = disk_key(&key);
        let format = self.renderer.pipelines.composition_format;
        if self
            .renderer
            .layer_cache
            .disk
            .holds(stored_key, place.size, format)
        {
            if let Some(composite) = self.kept_shader_output(child, effect, shader, place) {
                record_shader_only_outcome(node, composite, resolved, nested_slot);
            }
            return;
        }
        let pixels = u64::from(width) * u64::from(height);
        if !self.shader_draws_or_paces(effect, shader, place.layer_pixel_rect, place.size, pixels) {
            if node.parent.is_some() {
                *nested_slot = self.shader_placeholder(child, shader, place);
            }
            return;
        }
        self.plan_fresh_kept_shader(
            id,
            (node, child),
            (effect, shader, place, key),
            nested_slot,
            plan,
        );
    }

    fn plan_fresh_kept_shader<'a>(
        &mut self,
        id: usize,
        (node, child): (&FgNode, &ChildLayer),
        (effect, shader, place, key): (
            &RenderEffect,
            &'a Arc<RuntimeShader>,
            &ShaderPlace,
            LayerRasterCacheKey,
        ),
        nested_slot: &mut Option<ResolvedComposite>,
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
            if node.parent.is_some()
                && let Some(composite) = self.kept_shader_output(child, effect, shader, place)
            {
                *nested_slot = composite;
            }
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

    fn finish_unbatched_nested_shaders(
        &mut self,
        root: crate::scenes::SceneView<'_>,
        nodes: &[FgNode],
        candidates: &[ShaderOnlyCandidate],
        node_composites: &mut [Option<ResolvedComposite>],
    ) {
        for candidate in candidates {
            let node = &nodes[candidate.node_id];
            let (_, child) = root.child_of(node.layer, node.child_index);
            if node.parent.is_some()
                && let FgNodeKind::ShaderOnly(place) = &node.kind
                && let Some(effect) = child.effect.as_ref()
                && let RenderEffect::Shader { shader } = effect
                && let Some(composite) = self.kept_shader_output(child, effect, shader, place)
            {
                node_composites[candidate.node_id] = composite;
            }
        }
    }

    fn resolve_transient_shader_only(
        &mut self,
        child: &ChildLayer,
        effect: &RenderEffect,
        shader: &Arc<RuntimeShader>,
        place: &ShaderPlace,
    ) -> Option<ResolvedComposite> {
        if !self.effect_draws_now(effect, place.layer_pixel_rect, place.size) {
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

    fn encode_kept_shader_atlas(
        &mut self,
        fills: &[KeptShaderFill<'_>],
    ) -> Result<Vec<Option<FilledShader>>, String> {
        let limit = self.renderer.surface_atlases.limit();
        let storage = if self.renderer.copy_free == UploadMode::Mapped {
            EffectAtlasStorage::KeptInPlace
        } else {
            EffectAtlasStorage::Transient
        };
        let mut sizes = std::mem::take(&mut self.renderer.pass_scratch.blur_batch.dest_sizes);
        let mut pack = std::mem::take(&mut self.renderer.pass_scratch.blur_batch.dest_pack);
        sizes.clear();
        sizes.extend(fills.iter().map(|fill| fill.size));
        let shelf_width = match storage {
            EffectAtlasStorage::KeptInPlace => square_width(&sizes, limit),
            EffectAtlasStorage::Transient => {
                self.renderer.surface_atlases.shelf_width(&sizes, limit)
            }
        };
        pack_sizes_into(&sizes, limit, shelf_width, &mut pack);
        self.renderer.pass_scratch.blur_batch.dest_sizes = sizes;
        let mut atlases = std::mem::take(&mut self.renderer.pass_scratch.blur_batch.dest_atlases);
        let mut members = std::mem::take(&mut self.renderer.pass_scratch.blur_batch.kept_members);
        let mut sources = std::mem::take(&mut self.renderer.pass_scratch.blur_batch.kept_sources);
        self.acquire_effect_atlases_into(&pack.packer, limit, storage, &mut atlases);
        let slots = &pack.slots;
        let mut results: Vec<Option<FilledShader>> = vec![None; fills.len()];
        let run = (|| -> Result<(), String> {
            for (atlas_idx, atlas) in atlases.iter().enumerate() {
                members.clear();
                members.extend(
                    slots
                        .iter()
                        .copied()
                        .enumerate()
                        .filter_map(|(i, slot)| Some((i, slot.filter(|s| s.atlas == atlas_idx)?))),
                );
                if members.is_empty() {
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
                let held =
                    self.encode_shader_atlas(atlas, "Kept Shader Atlas Pass", batch_items)?;
                for &(i, slot) in &members {
                    let fill = &fills[i];
                    let retained = self.retain_kept_shader_slot(atlas, slot, fill, storage, &held);
                    results[i] = Some(retained);
                }
            }
            Ok(())
        })();
        sources.clear();
        members.clear();
        atlases.clear();
        self.renderer.pass_scratch.blur_batch.kept_sources = sources;
        self.renderer.pass_scratch.blur_batch.kept_members = members;
        self.renderer.pass_scratch.blur_batch.dest_atlases = atlases;
        self.renderer.pass_scratch.blur_batch.dest_pack = pack;
        run?;
        Ok(results)
    }

    fn retain_kept_shader_slot(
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
