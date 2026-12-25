// Shared surface-atlas batching for isolated foreground layers and the
// in-place decision for children that may draw straight into their parent.

use std::{ops::Range, rc::Rc};

use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::RenderEffect;

use super::{
    AtlasPlacement, BatchedEffect, Beneath, ChildFrame, CompositeSource, DeviceRect, FrameExecutor,
    LayerPass, Resolved, SourceDecision, SurfacePlan, SurfaceRender, batched_effect,
    capture::push_z_ordered_ops,
    child_surface_bound,
    effect_batch::EffectAtlasStorage,
    kept_shader_batch::{FilledShader, KeptShaderFill, kept_shader_composite},
    pack_sizes_into, square_width,
    surface_atlas::AtlasPacker,
    z_ordered_ops,
};
use crate::{
    collect::ChildLayer,
    draw_pass::{
        PassSegment, PassTarget, ResolvedComposite, SegmentLayout, SourceContent,
        pass_segment::{CompositesSpan, OpsSpan, PassSegmentScratch, PassSegmentSpec},
    },
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, copy_compatible},
    geometry::SegmentTransform,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::admission_gate::AdmissionGate,
    scenes::{LayerIndex, SceneView},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SurfaceStorage {
    Atlas,
    Standalone,
}

pub(super) struct SurfaceBatchMember {
    pub(super) index: usize,
    // The layer the child is a child of.
    pub(super) layer: LayerIndex,
    pub(super) child_index: usize,
    pub(super) plan: SurfacePlan,
    pub(super) retain: Option<LayerRasterCacheKey>,
    pub(super) storage: SurfaceStorage,
    pub(super) composites: Range<usize>,
    pub(super) child_pixels: RetainedPixels,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AtlasRetention {
    KeptInPlace,
    Transient,
}

// Whether `child`, a child of `layer`, renders its content flat.
pub(crate) fn renders_flat(layer: SceneView<'_>, child: &ChildLayer) -> bool {
    let content = layer.content(child);
    layer.effect(child).is_none()
        && !layer.reads_backdrop(child)
        && content.children().is_empty()
        && content.backdrop_layers().is_empty()
        && content.effect_layers().is_empty()
        && content.shadow_draws().is_empty()
}

pub(super) fn batched_foreground_effect(effect: &RenderEffect) -> Option<BatchedEffect<'_>> {
    let batched = batched_effect(effect)?;
    match batched {
        BatchedEffect::Blur(_) => Some(batched),
        BatchedEffect::Shader(shader) | BatchedEffect::BlurThenShader(_, shader)
            if shader.substrates().is_empty() =>
        {
            Some(batched)
        }
        _ => None,
    }
}

// Whether `child`, a child of `layer`, can read its surface from an atlas.
pub(crate) fn can_read_atlas_surface(layer: SceneView<'_>, child: &ChildLayer) -> bool {
    match layer.effect(child) {
        None => !layer.reads_backdrop(child),

        Some(effect) => !layer.reads_backdrop(child) && batched_foreground_effect(effect).is_some(),
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "flat children in their file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    /// Whether a child that can draw in place does this frame: unless its
    /// surface is cached or retained this frame, which it then resolves into
    /// the pass for `resolve_child`. Content that holds still costs less to
    /// composite from its cached surface than to draw again, and content that
    /// changes every frame, whose surface the cache stops keeping, would be
    /// drawn afresh into a surface it throws away.
    pub(super) fn draws_in_place(
        &mut self,
        pass: &mut LayerPass<'_>,
        index: usize,
        child: &ChildLayer,
    ) -> Result<bool, String> {
        let scale = pass.scale;
        let target = pass.window();
        let frame = ChildFrame::of(child, scale, &target);
        let Some(visible) = frame.visible else {
            return Ok(true);
        };
        let shown = child_surface_bound(child, frame.snap, scale, &target).unwrap_or(visible);
        let layer = pass.layer;
        let budget = self.surface_budget();
        let Some(plan) = SurfacePlan::of((layer, child), scale, frame.grid, shown, budget) else {
            return Ok(true);
        };
        let gate = AdmissionGate::drawn_in_place;
        let surface = match self.source_decision((layer, child), &plan, gate) {
            SourceDecision::Cached(surface) => surface,
            SourceDecision::Render(None) => return Ok(true),
            SourceDecision::Render(retain) => {
                let cleared = Beneath::over(wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
                self.render_planned_surface(
                    (layer, child),
                    &plan,
                    retain,
                    &cleared,
                    pass.blur_batch,
                )?
            }
        };
        pass.resolve(index, Resolved::Surface(Some(surface)));
        Ok(false)
    }

    // Renders the batch's members together. Copy-free, those the cache keeps go
    // into an atlas of their own, which the cache keeps while it keeps any of
    // them and reads in place, and the others into one the frame lets go;
    // otherwise all share one atlas the kept ones are copied out of.
    pub(super) fn render_surface_batch(
        &mut self,
        root: SceneView<'_>,
        (batch, member_composites): (&mut [SurfaceBatchMember], &[ResolvedComposite]),
        (shader_fills, filled_shaders): (&[KeptShaderFill<'_>], &mut Vec<Option<FilledShader>>),
        surfaces: &mut Vec<(usize, SurfaceRender)>,
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let mut standalone_len = 0;
        for i in 0..batch.len() {
            if batch[i].storage == SurfaceStorage::Standalone {
                if standalone_len != i {
                    batch.swap(standalone_len, i);
                }
                standalone_len += 1;
            }
        }
        let (standalone, atlased) = batch.split_at_mut(standalone_len);
        for member in standalone {
            surfaces.push((
                member.index,
                self.render_member_alone(root, member, member_composites, blur_batch)?,
            ));
        }
        let kept = if self.renderer.copy_free.is_mapped() {
            let mut kept_len = 0;
            for i in 0..atlased.len() {
                if atlased[i].retain.is_some() {
                    if kept_len != i {
                        atlased.swap(kept_len, i);
                    }
                    kept_len += 1;
                }
            }
            kept_len
        } else {
            0
        };
        let (kept, drawn) = atlased.split_at(kept);
        for (group, retention) in [
            (kept, AtlasRetention::KeptInPlace),
            (drawn, AtlasRetention::Transient),
        ] {
            match group {
                [] => {}
                [member] => {
                    surfaces.push((
                        member.index,
                        self.render_member_alone(root, member, member_composites, blur_batch)?,
                    ));
                }
                group => {
                    self.render_surface_atlas(
                        root,
                        (group, member_composites, retention),
                        (shader_fills, filled_shaders),
                        surfaces,
                        blur_batch,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn render_member_alone(
        &mut self,
        root: SceneView<'_>,
        member: &SurfaceBatchMember,
        member_composites: &[ResolvedComposite],
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<SurfaceRender, String> {
        let (layer, child) = root.child_of(member.layer, member.child_index);
        let composites = &member_composites[member.composites.clone()];
        if composites.is_empty() {
            let cleared = Beneath::over(wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
            return self.render_planned_surface(
                (layer, child),
                &member.plan,
                member.retain,
                &cleared,
                blur_batch,
            );
        }
        let plan = &member.plan;
        let texture = if member.retain.is_some() {
            Rc::new(
                self.renderer
                    .acquire_retained_surface(plan.width, plan.height),
            )
        } else {
            self.acquire_transient("Layer Surface", plan.width, plan.height)
        };
        self.renderer.frame_stats.record_isolated_layer_render(
            plan.width,
            plan.height,
            child.node_id,
            plan.surface_logical,
        );
        let mark = self.renderer.stand_in_mark();
        let content = layer.content(child);
        let ops = z_ordered_ops(content.draw_ops());
        let segment = PassSegment {
            scene: content,
            ops: &ops,
            composites,
            offset: [plan.surface_rect.x, plan.surface_rect.y],
            scissor: None,
            first_run_window: None,
            transform: SegmentTransform::IDENTITY,
            scale: plan.surface_scale,
        };
        let target = PassTarget {
            view: &texture.view,
            width: texture.width,
            height: texture.height,
        };
        self.renderer.encode_pass(
            (self.recorder, &mut self.scratch.pass),
            target,
            (&[segment], SegmentLayout::Stacked),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            "Layer Surface Pass",
        )?;
        let pixels = self.retained_pixels_since(mark).with(&member.child_pixels);
        let retained = member.retain.filter(|key| {
            self.retain_source(
                child.node_id,
                *key,
                Retained::surface(Rc::clone(&texture), pixels.clone()),
                None,
            )
        });
        Ok(plan.surface(
            CompositeSource {
                texture,
                content: retained.map_or(SourceContent::Transient, |key| {
                    SourceContent::retained(&key)
                }),
            },
            None,
            pixels,
        ))
    }

    fn render_surface_atlas(
        &mut self,
        root: SceneView<'_>,
        (group, member_composites, retention): (
            &[SurfaceBatchMember],
            &[ResolvedComposite],
            AtlasRetention,
        ),
        (shader_fills, filled_shaders): (&[KeptShaderFill<'_>], &mut Vec<Option<FilledShader>>),
        surfaces: &mut Vec<(usize, SurfaceRender)>,
        blur_batch: &mut super::surface_sources::BlurBatchScratch,
    ) -> Result<(), String> {
        let limit = self.renderer.surface_atlases.limit();
        let mut sizes = std::mem::take(&mut blur_batch.dest_sizes);
        let mut pack = std::mem::take(&mut blur_batch.dest_pack);
        sizes.clear();
        sizes.extend(
            group
                .iter()
                .map(|member| (member.plan.width, member.plan.height)),
        );
        let width = match retention {
            AtlasRetention::KeptInPlace => square_width(&sizes, limit),
            AtlasRetention::Transient => self.renderer.surface_atlases.shelf_width(&sizes, limit),
        };
        // Pack only the surfaces and acquire their textures first so folded
        // shader fills never move a surface or enlarge an atlas.
        pack_sizes_into(&sizes, limit, width, &mut pack);
        blur_batch.dest_sizes = sizes;
        let storage = match retention {
            AtlasRetention::KeptInPlace => EffectAtlasStorage::KeptInPlace,
            AtlasRetention::Transient => EffectAtlasStorage::Transient,
        };
        // A kept atlas stays in the cache for as long as its members do: it
        // takes its own size from the retained surfaces' pool, as the kept
        // surfaces did. A pooled size that serves later frames' atlases
        // held a kept one at up to four times the area its members need.
        let mut atlases = std::mem::take(&mut blur_batch.dest_atlases);
        let mut atlas_pixels = std::mem::take(&mut blur_batch.flat_per_atlas);
        self.acquire_effect_atlases_into(&pack.packer, limit, storage, &mut atlases);
        pack.slots.resize(group.len() + shader_fills.len(), None);
        let (surface_slots, fill_slots) = pack.slots.split_at_mut(group.len());
        let result = (|| -> Result<(), String> {
            self.encode_atlases(
                root,
                (group, member_composites, surface_slots),
                (shader_fills, filled_shaders.as_slice(), fill_slots),
                (&mut pack.packer, &atlases, &mut atlas_pixels),
            )?;
            for (member, placement) in group.iter().zip(surface_slots.iter().copied()) {
                let (layer, child) = root.child_of(member.layer, member.child_index);
                let surface = match placement {
                    Some(placement) => {
                        self.renderer.frame_stats.record_isolated_layer_render(
                            member.plan.width,
                            member.plan.height,
                            child.node_id,
                            member.plan.surface_logical,
                        );
                        let pixels = if member.composites.is_empty() {
                            atlas_pixels[placement.atlas].for_scene(layer.content(child))
                        } else {
                            atlas_pixels[placement.atlas].with(&member.child_pixels)
                        };
                        self.retain_from_atlas(
                            (root, member),
                            &atlases[placement.atlas],
                            (placement, retention, pixels),
                        )
                    }
                    None => {
                        self.render_member_alone(root, member, member_composites, blur_batch)?
                    }
                };
                surfaces.push((member.index, surface));
            }
            if fill_slots.iter().any(Option::is_some) {
                self.retain_folded_shaders(
                    (shader_fills, fill_slots),
                    (&atlases, &atlas_pixels, retention),
                    filled_shaders,
                );
            }
            Ok(())
        })();
        atlas_pixels.clear();
        atlases.clear();
        blur_batch.flat_per_atlas = atlas_pixels;
        blur_batch.dest_atlases = atlases;
        blur_batch.dest_pack = pack;
        result
    }

    fn retain_folded_shaders(
        &mut self,
        (fills, slots): (&[KeptShaderFill<'_>], &[Option<AtlasPlacement>]),
        (atlases, atlas_pixels, retention): (
            &[Rc<OffscreenTarget>],
            &[RetainedPixels],
            AtlasRetention,
        ),
        filled_shaders: &mut Vec<Option<FilledShader>>,
    ) {
        if filled_shaders.len() < fills.len() {
            filled_shaders.resize_with(fills.len(), || None);
        }
        for (index, (fill, placement)) in fills.iter().zip(slots.iter().copied()).enumerate() {
            let Some(placement) = placement else {
                continue;
            };
            // Copy final shader tiles out of transient or interim surface
            // atlases so a cached shader never pins a discarded atlas.
            let storage = if retention == AtlasRetention::KeptInPlace
                && atlas_pixels[placement.atlas].is_final()
            {
                EffectAtlasStorage::KeptInPlace
            } else {
                EffectAtlasStorage::Transient
            };
            // Every folded fill already passed shader readiness over the
            // transparent input, so sibling surface stand-ins do not apply.
            filled_shaders[index] = Some(self.retain_kept_shader_slot(
                &atlases[placement.atlas],
                placement,
                fill,
                storage,
                &RetainedPixels::Final,
            ));
        }
    }

    // Draws `group`'s members and any folded shader-only fills into `atlases`
    // where `placements` put them, returning the pending pipelines recorded
    // for each atlas pass.
    fn encode_atlases(
        &mut self,
        root: SceneView<'_>,
        (group, member_composites, placements): (
            &[SurfaceBatchMember],
            &[ResolvedComposite],
            &[Option<AtlasPlacement>],
        ),
        (shader_fills, already_filled, fill_placements): (
            &[KeptShaderFill<'_>],
            &[Option<FilledShader>],
            &mut [Option<AtlasPlacement>],
        ),
        (packer, atlases, per_atlas): (
            &mut AtlasPacker,
            &[Rc<OffscreenTarget>],
            &mut Vec<RetainedPixels>,
        ),
    ) -> Result<(), String> {
        let mut ops = std::mem::take(&mut self.renderer.stage_side_scratch.foreground.flat_ops);
        let mut segments =
            std::mem::take(&mut self.renderer.stage_side_scratch.foreground.flat_segments);
        ops.clear();
        segments.clear();
        ops.extend(group.iter().map(|member| {
            let (layer, child) = root.child_of(member.layer, member.child_index);
            push_z_ordered_ops(layer.content(child).draw_ops(), &mut segments.ops)
        }));
        per_atlas.clear();
        let result = (|| -> Result<(), String> {
            for (atlas_index, atlas) in atlases.iter().enumerate() {
                let mark = self.renderer.stand_in_mark();
                segments.specs.clear();
                segments.composites.clear();
                segments
                    .specs
                    .extend(group.iter().zip(placements).zip(&ops).filter_map(
                        |((member, placement), &ops)| {
                            let placement =
                                placement.filter(|placement| placement.atlas == atlas_index)?;
                            Some(surface_segment_spec(root, member, placement, ops))
                        },
                    ));
                let shader_draws = self.fold_shaders_into_atlas(
                    (
                        root,
                        member_composites,
                        atlas_index,
                        (atlas.width, atlas.height),
                    ),
                    packer,
                    (shader_fills, already_filled, fill_placements),
                    &mut segments,
                );
                let target = PassTarget {
                    view: &atlas.view,
                    width: atlas.width,
                    height: atlas.height,
                };
                let viewport = self
                    .renderer
                    .surface_atlases
                    .pass_viewport((atlas.width, atlas.height));
                let layout = SegmentLayout::SideBySide { viewport };
                self.renderer.encode_pass(
                    (self.recorder, &mut self.scratch.pass),
                    target,
                    (segments.view(root, &[], member_composites), layout),
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    "Layer Surface Atlas Pass",
                )?;
                if shader_draws > 0 {
                    let effects = &self.renderer.effect_renderer.debug_effects;
                    effects.set(effects.get().saturating_add(shader_draws));
                }
                per_atlas.push(self.retained_pixels_since(mark));
            }
            Ok(())
        })();
        segments.clear();
        ops.clear();
        self.renderer.stage_side_scratch.foreground.flat_segments = segments;
        self.renderer.stage_side_scratch.foreground.flat_ops = ops;
        result
    }

    fn fold_shaders_into_atlas(
        &mut self,
        (root, member_composites, atlas_index, bounds): (
            SceneView<'_>,
            &[ResolvedComposite],
            usize,
            (u32, u32),
        ),
        packer: &mut AtlasPacker,
        (shader_fills, already_filled, fill_placements): (
            &[KeptShaderFill<'_>],
            &[Option<FilledShader>],
            &mut [Option<AtlasPlacement>],
        ),
        segments: &mut PassSegmentScratch,
    ) -> u32 {
        if shader_fills.is_empty()
            || self
                .renderer
                .pass_uses_depth(segments.view(root, &[], member_composites))
        {
            return 0;
        }
        let mut order: smallvec::SmallVec<[usize; 16]> = (0..shader_fills.len())
            .filter(|&index| {
                fill_placements[index].is_none()
                    && already_filled.get(index).and_then(Option::as_ref).is_none()
            })
            .collect();
        cranpose_ui_graphics::shared_sort::sort_positions(&mut order, &mut |a, b| {
            shader_fills[b].size.1.cmp(&shader_fills[a].size.1)
        });
        let mut drawn = 0u32;
        for fill_idx in order {
            let fill = &shader_fills[fill_idx];
            let Some(placement) = packer.place_within(atlas_index, bounds, fill.size) else {
                continue;
            };
            fill_placements[fill_idx] = Some(placement);
            let input = self.transparent_input(fill.shader);
            let source = self
                .renderer
                .transparent_source(self.recorder, fill.size, input);
            let comp_index = segments.composites.len();
            segments
                .composites
                .push(kept_shader_composite(source, fill, placement));
            segments.specs.push(PassSegmentSpec {
                scene: None,
                ops: OpsSpan::Empty,
                composites: CompositesSpan::Scratch(comp_index, comp_index + 1),
                offset: [0.0, 0.0],
                scissor: Some((placement.x, placement.y, fill.size.0, fill.size.1)),
                first_run_window: None,
                transform: SegmentTransform::IDENTITY,
                scale: 1.0,
            });
            drawn = drawn.saturating_add(1);
        }
        drawn
    }

    // The member's surface in `atlas`, kept by the cache when it admits it: in
    // place when the atlas holds kept members alone, else copied out into a
    // texture of its own.
    fn retain_from_atlas(
        &mut self,
        (root, member): (SceneView<'_>, &SurfaceBatchMember),
        atlas: &Rc<OffscreenTarget>,
        (placement, retention, pixels): (AtlasPlacement, AtlasRetention, RetainedPixels),
    ) -> SurfaceRender {
        let plan = &member.plan;
        let (_, child) = root.child_of(member.layer, member.child_index);
        let region = DeviceRect {
            x: placement.x as f32,
            y: placement.y as f32,
            width: plan.width as f32,
            height: plan.height as f32,
        };
        let in_atlas = plan.surface(
            CompositeSource {
                texture: Rc::clone(atlas),
                content: SourceContent::Transient,
            },
            Some(region),
            pixels.clone(),
        );
        let Some(key) = member.retain else {
            return in_atlas;
        };
        if retention != AtlasRetention::KeptInPlace {
            return self.copy_out_of_atlas(child, member, atlas, placement, key, in_atlas);
        }
        let transient = self.transient_descriptor(atlas);
        if !self.retain_source(
            child.node_id,
            key,
            Retained::surface_in(Rc::clone(atlas), region, pixels.clone()),
            transient,
        ) {
            return in_atlas;
        }
        plan.surface(
            CompositeSource {
                texture: Rc::clone(atlas),
                content: SourceContent::retained(&key),
            },
            Some(region),
            pixels,
        )
    }

    fn copy_out_of_atlas(
        &mut self,
        child: &ChildLayer,
        member: &SurfaceBatchMember,
        atlas: &Rc<OffscreenTarget>,
        placement: AtlasPlacement,
        key: LayerRasterCacheKey,
        mut in_atlas: SurfaceRender,
    ) -> SurfaceRender {
        let plan = &member.plan;
        let retained = Rc::new(
            self.renderer
                .acquire_retained_surface(plan.width, plan.height),
        );
        if !copy_compatible(atlas, &retained) {
            return in_atlas;
        }
        self.recorder.copy_texture_region(TextureRegionCopy {
            source: atlas,
            source_origin: [placement.x, placement.y],
            dest: &retained,
            dest_origin: [0, 0],
            size: [plan.width, plan.height],
        });
        if !self.retain_source(
            child.node_id,
            key,
            Retained::surface(retained, in_atlas.pixels.clone()),
            None,
        ) {
            return in_atlas;
        }
        in_atlas.source.content = SourceContent::retained(&key);
        in_atlas
    }
}

fn surface_segment_spec(
    root: SceneView<'_>,
    member: &SurfaceBatchMember,
    placement: AtlasPlacement,
    ops: OpsSpan,
) -> PassSegmentSpec {
    let (layer, child) = root.child_of(member.layer, member.child_index);
    let plan = &member.plan;
    PassSegmentSpec {
        scene: Some(layer.content(child).layer()),
        ops,
        composites: CompositesSpan::Pending(member.composites.start, member.composites.end),
        offset: [
            plan.surface_rect.x - placement.x as f32,
            plan.surface_rect.y - placement.y as f32,
        ],
        scissor: Some((placement.x, placement.y, plan.width, plan.height)),
        first_run_window: None,
        transform: SegmentTransform::IDENTITY,
        scale: plan.surface_scale,
    }
}
