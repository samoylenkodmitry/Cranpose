// Backdrop effects in stages: the backdrops that read the same page share
// their captures, blurs and substrates, and each keeps its result by content.

use std::{
    hash::{Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::{LayerRasterCacheKey, RasterScale};
use cranpose_ui_graphics::{MAX_SUBSTRATES, Rect, RenderEffect, SubstrateSpec};

use super::{
    Blocker, ChildFrame, CompositeSource, FrameExecutor, LayerPass, MAX_ATLAS_DIM, PendingBackdrop,
    SideRegionSinks, StageSideRegions, StageSideScratch, backdrop_blit, backdrop_written,
    batched_effect, blit_read_rect, capture, capture_window, child_composite_support, composite_z,
    direct_page::{DirectPageSource, stage_composites_into},
    direct_side_slots, domain_read_rect, effect_reads, ensure_sorted_by_key, filtered_ops_in_range,
    grid_rounded_mask, log_stage,
    pending_backdrop::body_and_reads,
    record_side_result_copies, shaded_backdrop, shader_tail, stage_blur_regions,
    stage_diagnostics_enabled,
    stage_plan::{
        AtlasView, ResolveStages, StageLayout, StagePlanScratch, atlas_independent,
        backdrop_cache_keys_use_pending, expanded_backdrop_rect, hash_beneath,
        item_cache_signature,
    },
    stage_substrate_regions,
    surface_atlas::AtlasPlacement,
};
use crate::{
    capture_hash::{capture_hasher, hash_capture_composites, hash_capture_ops},
    collect::ChildLayer,
    draw_pass::{ResolvedComposite, ResolvedCompositeKind, SourceContent},
    effect_renderer::{AtlasBlurOutput, AtlasSideWork},
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor},
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    render::admission_gate::{AdmissionGate, NodeGate},
};

#[expect(clippy::multiple_inherent_impl, reason = "backdrop stages in its file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn run_stages<'scene>(
        &mut self,
        pass: &mut LayerPass<'scene>,
        stages: &mut ResolveStages<'scene>,
    ) -> Result<(), String> {
        if stages.is_empty() {
            return Ok(());
        }
        self.run_pending_stages(pass, stages)
    }

    // Out of line: only a page with backdrop effects has stages.
    #[inline(never)]
    fn run_pending_stages<'scene>(
        &mut self,
        pass: &mut LayerPass<'scene>,
        stages: &mut ResolveStages<'scene>,
    ) -> Result<(), String> {
        let mut plan = std::mem::take(&mut self.renderer.stage_side_scratch.plan);
        let pending = stages.sort_in_place(&mut plan.sort_order);
        let stage_count = pending.last().map_or(0, |item| item.stage + 1);
        self.renderer.frame_stats.record_stages(stage_count as u32);
        let diagnose = stage_diagnostics_enabled();
        let mut shaded = std::mem::take(&mut self.renderer.stage_side_scratch.shaded);
        shaded.clear();
        std::mem::swap(pass.blockers, &mut plan.blockers);
        let limit = self.renderer.max_texture_dim().min(MAX_ATLAS_DIM);
        let shelf_width = pass.shelf_width();
        let result = (|| -> Result<(), String> {
            let mut start = 0;
            while start < pending.len() {
                let stage = pending[start].stage;
                let end = start + pending[start..].partition_point(|item| item.stage == stage);
                pass.blockers.clear();
                pass.blockers
                    .extend(pending[start..].iter().map(|item| Blocker {
                        z: item.z,
                        rect: item.capture_rect,
                    }));
                let slice = &mut pending[start..end];
                let independent = slice.iter().all(|item| atlas_independent(item));
                let layout = if independent {
                    None
                } else {
                    plan.plan(slice, limit, shelf_width);
                    Some(&mut plan.layout)
                };
                let items = self.take_uncached(pass, slice, layout, limit, &mut shaded);
                if !items.is_empty() {
                    if independent {
                        plan.plan(items, limit, shelf_width);
                    }
                    if diagnose {
                        log_stage(stage, items);
                    }
                    self.run_stage_into(pass, items, &mut plan)?;
                    self.admit_backdrops(items, pass.scale, &mut plan.outputs);
                    pass.pending.append(&mut plan.outputs);
                }
                plan.clear_outputs();
                start = end;
            }
            self.flush_shaded_backdrops(pass, limit, &mut shaded);
            Ok(())
        })();
        pass.blockers.clear();
        std::mem::swap(pass.blockers, &mut plan.blockers);
        plan.clear_outputs();
        shaded.clear();
        stages.clear();
        self.renderer.stage_side_scratch.plan = plan;
        self.renderer.stage_side_scratch.shaded = shaded;
        result
    }

    fn take_uncached<'a, 'scene>(
        &mut self,
        pass: &mut LayerPass<'_>,
        items: &'a mut [PendingBackdrop<'scene>],
        layout: Option<&mut StageLayout>,
        limit: u32,
        shaded: &mut shaded_backdrop::ShadedBackdropScratch,
    ) -> &'a [PendingBackdrop<'scene>] {
        let cache_keys_use_pending = backdrop_cache_keys_use_pending(pass);
        if cache_keys_use_pending
            && items
                .iter()
                .any(|item| item.node_id.is_some() && item.is_kept())
        {
            ensure_sorted_by_key(pass.pending, composite_z);
        }
        for (index, item) in items.iter_mut().enumerate() {
            let signature = item_cache_signature(item, layout.as_deref(), index, limit);
            item.key = self.backdrop_cache_key(pass, item, signature, cache_keys_use_pending);
        }
        self.take_cached_stage_members(pass, items, layout, limit, shaded)
    }

    fn backdrop_cache_key(
        &self,
        pass: &LayerPass<'_>,
        item: &PendingBackdrop<'_>,
        layout: u64,
        cache_keys_use_pending: bool,
    ) -> Option<LayerRasterCacheKey> {
        let node_id = item.node_id?;
        let input_hash = item.input_hash()?;
        if !cache_keys_use_pending {
            return None;
        }
        let scale = pass.scale;
        let mut hasher = capture_hasher();
        if !hash_beneath(pass, item.capture_rect, scale, &mut hasher) {
            return None;
        }
        let window = capture_window(item.capture_rect);
        let ops = filtered_ops_in_range(pass.layer.draw_ops(), pass.start_z, item.z, &[]);
        hash_capture_ops(pass.layer, &ops, window, scale, &mut hasher);
        let pending_end = pass
            .pending
            .partition_point(|composite| composite.z_index < item.z);
        if !hash_capture_composites(
            pass.drawn_below(item.z),
            &pass.pending[..pending_end],
            window,
            &mut hasher,
        ) {
            return None;
        }
        layout.hash(&mut hasher);
        let in_slot = layout != 0
            && item.batched.is_some_and(|effect| {
                effect.shader().is_some() && !effect.substrates().contains(&SubstrateSpec::Mean)
            });
        let [x, y, width, height] = if in_slot {
            [0.0, 0.0, item.capture_rect.width, item.capture_rect.height]
        } else {
            item.layer_pixel_rect()
        };
        Some(LayerRasterCacheKey::backdrop_effect(
            Some(node_id),
            hasher.finish(),
            input_hash,
            Rect {
                x,
                y,
                width,
                height,
            },
            item.capture_rect.pixel_size(),
            RasterScale::from_scale(scale),
        ))
    }

    fn admit_backdrops(
        &mut self,
        items: &[PendingBackdrop<'_>],
        scale: f32,
        outputs: &mut [ResolvedComposite],
    ) {
        for item in items {
            let (Some(key), Some(node_id)) = (item.key, item.node_id) else {
                continue;
            };
            let (width, height) = item.capture_rect.pixel_size();
            self.renderer
                .frame_stats
                .record_layer_cache_miss(&key, width, height);
            if self.renderer.gates.observe_node(
                (node_id, NodeGate::Backdrop),
                key,
                AdmissionGate::pinned,
                &mut self.renderer.frame_txn,
            ) {
                self.admit_backdrop(item, key, node_id, scale, outputs);
            }
        }
    }

    fn admit_backdrop(
        &mut self,
        item: &PendingBackdrop<'_>,
        key: LayerRasterCacheKey,
        node_id: NodeId,
        scale: f32,
        outputs: &mut [ResolvedComposite],
    ) {
        let Some(output) = outputs
            .iter_mut()
            .find(|composite| composite.z_index == item.z)
        else {
            return;
        };
        let Some(descriptor) = self.transient_descriptor(&output.source) else {
            return;
        };
        let retained = Retained::composite(
            Rc::clone(&output.source),
            output.kind.clone(),
            self.page_retained_pixels(),
        );
        if !self
            .renderer
            .stage_layer_insert(key, retained, Some(descriptor))
        {
            return;
        }
        self.renderer.frame_stats.record_backdrop_admission();
        self.renderer
            .frame_txn
            .stage_node_admission(node_id, NodeGate::Backdrop);
        output.content = self.backdrop_source_content(item, key, scale, &output.kind);
    }

    pub(super) fn transient_descriptor(
        &self,
        texture: &Rc<OffscreenTarget>,
    ) -> Option<FrameTextureDescriptor> {
        self.transients
            .iter()
            .find(|(_, transient)| Rc::ptr_eq(transient, texture))
            .map(|(descriptor, _)| *descriptor)
    }

    fn run_stage_into(
        &mut self,
        pass: &mut LayerPass<'_>,
        items: &[PendingBackdrop<'_>],
        plan: &mut StagePlanScratch,
    ) -> Result<(), String> {
        plan.singles.clear();
        plan.singles.resize(items.len(), None);
        plan.outputs.clear();
        let result = (|| {
            let scale = pass.scale;
            let stage_end = items.iter().map(|item| item.z).max().unwrap_or(0);
            if capture::stage_needs_page_flush(pass, items, plan, stage_end) {
                self.flush_page(pass, stage_end)?;
            }
            for (index, item) in items.iter().enumerate() {
                if plan.layout.placements[index].is_none() {
                    plan.singles[index] =
                        Some(self.capture(pass, item.z, item.capture_rect, "Backdrop Capture")?);
                }
            }
            let atlas_count = plan.layout.atlas_sizes.len();
            for atlas_index in 0..atlas_count {
                if !plan.fill_view_members(atlas_index) {
                    continue;
                }
                let mut scratch = std::mem::take(&mut self.renderer.stage_side_scratch);
                let ab = &self.renderer.ablation;
                let direct_mode = if ab.blur || ab.glass || ab.substrates {
                    DirectPageSource::None
                } else {
                    plan.try_page_source_members(pass, items, &mut scratch.capture)
                };
                self.renderer.stage_side_scratch = scratch;
                let captured;
                let (texture, members) = if direct_mode != DirectPageSource::None {
                    (&pass.page.texture, plan.page_members.as_slice())
                } else {
                    let (w, h) = plan.layout.atlas_sizes[atlas_index];
                    captured = self.acquire_transient("Backdrop Capture Atlas", w, h);
                    plan.fill_capture_regions(items);
                    self.capture_regions(
                        pass,
                        &plan.capture_regions,
                        &captured,
                        "Backdrop Capture Atlas Pass",
                    )?;
                    (&captured, plan.view_members.as_slice())
                };
                let target_blended = direct_mode == DirectPageSource::TargetBlendedSubstrates;
                let view = AtlasView {
                    layout: &plan.layout,
                    atlas: atlas_index,
                    members,
                };
                let composite_mode = direct_mode.composite_mode(self.renderer.ablation.glass);
                let mut scratch = std::mem::take(&mut self.renderer.stage_side_scratch);
                let side_result = self
                    .stage_side_regions(&mut scratch, texture, items, &view, scale, target_blended)
                    .map(|side| {
                        stage_composites_into(
                            texture,
                            side.as_ref(),
                            items,
                            view.members,
                            composite_mode,
                            &mut plan.outputs,
                        );
                    });
                self.renderer.stage_side_scratch = scratch;
                side_result?;
            }
            let out = &mut plan.outputs;
            self.resolve_single_backdrops(items, &mut plan.singles, scale, pass.blur_batch, out)?;
            Ok(())
        })();
        plan.singles.clear();
        result
    }

    pub(super) fn resolve_child_backdrop(
        &mut self,
        pass: &mut LayerPass<'_>,
        child: &ChildLayer,
        frame: &ChildFrame,
    ) -> Result<Option<ResolvedComposite>, String> {
        let staged = !self.renderer.ablation.stages;
        match pass.layer.backdrop_read(child).filter(|_| staged) {
            Some(read) => self.resolve_backdrop_read(pass, child, frame, read),
            None => Ok(None),
        }
    }

    // Out of line: few children read their backdrop.
    #[inline(never)]
    fn resolve_backdrop_read(
        &mut self,
        pass: &mut LayerPass<'_>,
        child: &ChildLayer,
        frame: &ChildFrame,
        (backdrop, alpha): (&RenderEffect, f32),
    ) -> Result<Option<ResolvedComposite>, String> {
        let scale = pass.scale;
        let (snap, dest, z) = (frame.snap, frame.dest, child.z_index);
        let Some(visible) = backdrop_written(child, backdrop, snap, scale, &pass.window()) else {
            return Ok(None);
        };
        let Some(support) =
            child_composite_support(child, backdrop.output_support(), snap, scale, visible)
        else {
            return Ok(None);
        };
        let expanded =
            expanded_backdrop_rect(backdrop, visible, frame.translation.map(|_| dest), scale);
        let capture_rect = expanded
            .intersect(pass.capture_bounds().unwrap_or(expanded))
            .unwrap_or(visible)
            .snap_out();
        let (body, reads) = body_and_reads(backdrop, dest, support, capture_rect, scale);
        let mut item = PendingBackdrop {
            z,
            alpha,
            node_id: child.node_id,
            key: None,
            capture_rect,
            layer_rect: dest,
            visible,
            effect: backdrop,
            rounded_mask: grid_rounded_mask(child, snap, scale),
            batched: batched_effect(backdrop),
            heavy: false,
            stage: 0,
            support: Some(support),
            body,
            reads,
        };
        if !self.backdrop_draws_now(&mut item) {
            return Ok(self.backdrop_placeholder(&item, scale));
        }
        let cache_keys_use_pending = backdrop_cache_keys_use_pending(pass);
        if cache_keys_use_pending && item.node_id.is_some() && item.is_kept() {
            ensure_sorted_by_key(pass.pending, composite_z);
        }
        if item
            .batched
            .is_some_and(|effect| !effect.substrates().is_empty())
        {
            let limit = self.renderer.max_texture_dim().min(MAX_ATLAS_DIM);
            let mut plan = std::mem::take(&mut self.renderer.stage_side_scratch.plan);
            plan.plan(std::slice::from_ref(&item), limit, pass.shelf_width());
            let placed = plan.layout.placements[0].is_some();
            let signature = plan.layout.signature(0);
            let staged = if placed {
                item.key = self.backdrop_cache_key(pass, &item, signature, cache_keys_use_pending);
                if let Some(cached) = self.cached_backdrop(&item, scale) {
                    Some(Ok(Some(cached)))
                } else {
                    let items = std::slice::from_ref(&item);
                    Some(self.run_stage_into(pass, items, &mut plan).and_then(|()| {
                        self.admit_backdrops(items, scale, &mut plan.outputs);
                        plan.outputs.pop().map(Some).ok_or_else(|| {
                            "a child backdrop substrate produced no composite".into()
                        })
                    }))
                }
            } else {
                None
            };
            plan.clear_outputs();
            self.renderer.stage_side_scratch.plan = plan;
            if let Some(result) = staged {
                return result;
            }
        }
        item.key = self.backdrop_cache_key(pass, &item, 0, cache_keys_use_pending);
        if let Some(cached) = self.cached_backdrop(&item, scale) {
            return Ok(Some(cached));
        }
        let capture = self.capture(pass, z, capture_rect, "Child Backdrop Capture")?;
        let mut output = self.resolve_captured_backdrop(&item, capture, scale)?;
        self.admit_backdrops(
            std::slice::from_ref(&item),
            scale,
            std::slice::from_mut(&mut output),
        );
        Ok(Some(output))
    }

    fn stage_side_regions<'s>(
        &mut self,
        side_scratch: &'s mut StageSideScratch,
        atlas: &Rc<OffscreenTarget>,
        items: &[PendingBackdrop<'_>],
        view: &AtlasView<'_>,
        scale: f32,
        keep_in_result: bool,
    ) -> Result<Option<StageSideRegions<'s>>, String> {
        side_scratch.clear();
        let members = &view.members;
        if !self.renderer.ablation.blur {
            side_scratch.blurred.extend(
                members
                    .iter()
                    .enumerate()
                    .filter_map(|(member, (index, _))| {
                        Some((member, items[*index].batched?.blur()?))
                    }),
            );
        }
        let no_substrates = members.iter().all(|(i, _)| view.substrates(*i).is_empty());
        if side_scratch.blurred.is_empty() && no_substrates {
            return Ok(None);
        }
        let mut sinks = SideRegionSinks {
            regions: &mut side_scratch.regions,
            region_slots: &mut side_scratch.region_slots,
            averaged: &mut side_scratch.averaged,
            average_slots: &mut side_scratch.average_slots,
            keep_in_result,
        };
        stage_blur_regions(
            &side_scratch.blurred,
            members,
            items,
            view,
            scale,
            &mut sinks,
            &mut side_scratch.slots,
        )?;
        stage_substrate_regions(
            items,
            view,
            scale,
            self.renderer.ablation.substrates,
            &side_scratch.slots,
            sinks,
            &mut side_scratch.member_regions,
        )?;
        if side_scratch.regions.is_empty() && side_scratch.averaged.is_empty() {
            return Ok(Some(StageSideRegions {
                result: Rc::clone(atlas),
                blurred: &side_scratch.slots,
                substrates: &side_scratch.member_regions,
            }));
        }
        let result = self.encode_side_regions(atlas, members, view, side_scratch);
        Ok(Some(StageSideRegions {
            result,
            blurred: &side_scratch.slots,
            substrates: &side_scratch.member_regions,
        }))
    }

    fn encode_side_regions(
        &mut self,
        atlas: &Rc<OffscreenTarget>,
        members: &[(usize, AtlasPlacement)],
        view: &AtlasView<'_>,
        side_scratch: &mut StageSideScratch,
    ) -> Rc<OffscreenTarget> {
        let (width, height) = view.side_size();
        let direct = direct_side_slots(
            &mut side_scratch.regions,
            &side_scratch.region_slots,
            &mut side_scratch.averaged,
            &side_scratch.average_slots,
        );
        let blur_scratch = self.acquire_transient("Backdrop Blur Scratch", width, height);
        let result = self.acquire_transient("Backdrop Blur Result", width, height);
        let substrate_count = members
            .iter()
            .map(|(i, _)| view.substrates(*i).len() as u32)
            .sum();
        self.renderer
            .effect_renderer
            .record_substrates(substrate_count);
        let blur_output = if direct {
            AtlasBlurOutput::Keep(atlas)
        } else {
            AtlasBlurOutput::Result
        };
        let _passes = self.renderer.effect_renderer.encode_blur_atlas_passes(
            self.recorder,
            &self.renderer.device,
            atlas,
            &blur_scratch,
            &result,
            AtlasSideWork {
                blurs: &side_scratch.regions,
                averages: &side_scratch.averaged,
                blur_output,
            },
        );
        if !direct {
            record_side_result_copies(
                self.recorder,
                &result,
                atlas,
                &side_scratch.regions,
                &side_scratch.region_slots,
                &side_scratch.averaged,
                &side_scratch.average_slots,
            );
        }
        result
    }

    // Resolves one backdrop effect from its own capture texture: a shader
    // tail draws in the final pass, anything else is applied into a texture
    // and blitted with the effect's mask.
    pub(super) fn resolve_captured_backdrop(
        &mut self,
        item: &PendingBackdrop<'_>,
        capture: Rc<OffscreenTarget>,
        scale: f32,
    ) -> Result<ResolvedComposite, String> {
        let layer_pixel_rect = item.layer_pixel_rect();
        let scissor = item.support.unwrap_or(item.visible);
        if let Some((pre_shader, shader)) = shader_tail(item.effect)
            && item.composites_tail(shader)
        {
            let source = match pre_shader {
                Some(effect) => {
                    let reads = effect_reads(
                        effect,
                        domain_read_rect(item.effect, item.layer_rect, item.capture_rect, scale),
                        item.layer_rect,
                        item.capture_rect,
                        scale,
                    );
                    self.apply_effect(&capture, effect, layer_pixel_rect, reads, "Backdrop Effect")?
                }
                None => capture,
            };
            return Ok(ResolvedComposite {
                z_index: item.z,
                source,
                content: SourceContent::Transient,
                dest: item.capture_rect.tuple(),
                scissor: Some(item.support.unwrap_or(item.visible).tuple()),
                kind: ResolvedCompositeKind::Shader {
                    shader: Arc::clone(shader),
                    layer_pixel_rect,
                    source_region: None,
                    source_logical_size: None,
                    substrate_regions: [None; MAX_SUBSTRATES],
                    rounded_mask: item.rounded_mask,
                    alpha: item.alpha,
                },
            });
        }
        let reads = effect_reads(
            item.effect,
            blit_read_rect(scissor, item.capture_rect, wgpu::FilterMode::Nearest),
            item.layer_rect,
            item.capture_rect,
            scale,
        );
        let result = self.apply_effect(
            &capture,
            item.effect,
            layer_pixel_rect,
            reads,
            "Backdrop Effect",
        )?;
        let source = CompositeSource {
            texture: result,
            content: SourceContent::Transient,
        };
        Ok(backdrop_blit(item, source, None))
    }
}
