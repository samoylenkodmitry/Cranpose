// A child's surface: from the layer cache, or rendered and kept there.

use std::{ops::Range, rc::Rc};

use cranpose_core::NodeId;
use cranpose_render_common::{graph::ProjectiveTransform, raster_cache::LayerRasterCacheKey};
use cranpose_ui_graphics::{Point, Rect, RenderEffect, RenderHash};

use super::{
    AtlasPlacement, Beneath, CompositeSource, DeviceRect, FrameExecutor, Page, PagePlacement,
    SourceDecision, SurfacePlan, SurfaceRender, ThroughEffect, can_read_atlas_surface,
    effect_batch::{
        AdmittedEffect, BlurWorkItem, EffectOutcome, EffectWork, PackedEffectSlot, ShaderWorkItem,
    },
    flat_children::SurfaceBatchMember,
    foreground_batch::FgNode,
    layer_pixel_rect, quad_device_bounds, shader_layers, snap_delta_for_anchor,
    surface_atlas::{PackScratch, ScratchPacking, pack_sizes_into},
};
use crate::{
    collect::ChildLayer,
    draw_pass::{
        ResolvedComposite, SourceContent,
        pass_segment::{OpsSpan, PassSegmentScratch},
    },
    effect_renderer::{BlurInput, BlurRegion, EffectReads},
    frame_graph::{
        FrameCommandRecorder, FrameTextureDescriptor, TextureRegionCopy, copy_compatible,
    },
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::admission_gate::{AdmissionGate, NodeGate},
    scenes::SceneView,
};

// Reused scratch storage for packing standalone blur sources into transient
// atlases without per-frame or per-miss temporary vectors.
#[derive(Default)]
pub(super) struct SourcePackScratch {
    pending: Vec<usize>,
    compatible: Vec<usize>,
    rest: Vec<usize>,
    sizes: Vec<(u32, u32)>,
    members: Vec<(usize, AtlasPlacement)>,
    pack: PackScratch,
    pub(super) atlases: Vec<(Rc<OffscreenTarget>, Range<usize>)>,
    pub(super) placements: Vec<(usize, (u32, u32, u32, u32))>,
}

impl SourcePackScratch {
    fn clear_outputs(&mut self) {
        self.atlases.clear();
        self.placements.clear();
    }
}

#[derive(Clone, Copy)]
pub(super) enum StorageBucket {
    Kept,
    Transient,
}

#[derive(Default)]
pub(super) struct BlurEmitScratch {
    pub(super) regions: Vec<BlurRegion>,
    pub(super) pure_members: Vec<PackedEffectSlot>,
    pub(super) chain_members: Vec<(usize, (u32, u32, u32, u32))>,
}

impl BlurEmitScratch {
    fn clear(&mut self) {
        self.regions.clear();
        self.pure_members.clear();
        self.chain_members.clear();
    }
}

// Reused scratch storage for grouping and packing foreground effect batches
// across frames without reallocating atlas or shelf vectors on cache misses.
#[derive(Default)]
pub(crate) struct BlurBatchScratch {
    pub(super) blurs: Vec<BlurWorkItem>,
    pub(super) group: Vec<BlurWorkItem>,
    pub(super) rest: Vec<BlurWorkItem>,
    pub(super) singletons: Vec<Option<BlurWorkItem>>,
    pub(super) pure_blurs: Vec<usize>,
    pub(super) chain_blurs: Vec<usize>,
    pub(super) shaders: Vec<ShaderWorkItem>,
    pub(super) admitted: Vec<AdmittedEffect>,
    pub(super) kept_admitted: Vec<AdmittedEffect>,
    pub(super) transient_admitted: Vec<AdmittedEffect>,
    pub(super) dest_sizes: Vec<(u32, u32)>,
    pub(super) dest_pack: PackScratch,
    pub(super) dest_atlases: Vec<Rc<OffscreenTarget>>,
    pub(super) scratch_sizes: Vec<(u32, u32)>,
    pub(super) scratch_pack: PackScratch,
    pub(super) scratch_extents: Vec<(u32, u32)>,
    pub(super) members: Vec<PackedEffectSlot>,
    pub(super) outcomes: Vec<Option<EffectOutcome>>,
    pub(super) flat_per_atlas: Vec<RetainedPixels>,
    pub(super) kept_members: Vec<(usize, AtlasPlacement)>,
    pub(super) kept_sources: Vec<Rc<OffscreenTarget>>,
    pub(super) fg_node_composites: Vec<Option<ResolvedComposite>>,
    pub(super) fg_node_pixels: Vec<RetainedPixels>,
    pub(super) fg_level_ids: Vec<usize>,
    pub(super) fg_surfaces: Vec<(usize, SurfaceRender)>,
    pub(super) emit: BlurEmitScratch,
    pub(super) packing: SourcePackScratch,
}

#[derive(Default)]
pub(super) struct ForegroundPlanScratch {
    pub(super) nodes: Vec<FgNode>,
    pub(super) cached_composites: Vec<Option<ResolvedComposite>>,
}

impl ForegroundPlanScratch {
    pub(super) fn clear(&mut self) {
        self.nodes.clear();
        self.cached_composites.clear();
    }
}

#[derive(Default)]
pub(crate) struct ForegroundBatchScratch {
    pub(super) plan: ForegroundPlanScratch,
    pub(super) fg_surface_batch: Vec<SurfaceBatchMember>,
    pub(super) fg_member_composites: Vec<ResolvedComposite>,
    pub(super) fg_effect_work: Vec<EffectWork>,
    pub(super) flat_ops: Vec<OpsSpan>,
    pub(crate) flat_segments: PassSegmentScratch,
}

impl BlurBatchScratch {
    pub(super) fn bucket(&self, bucket: StorageBucket) -> &[AdmittedEffect] {
        match bucket {
            StorageBucket::Kept => &self.kept_admitted,
            StorageBucket::Transient => &self.transient_admitted,
        }
    }

    pub(super) fn split_admitted(&mut self, copy_free: crate::frame_graph::UploadMode) {
        self.kept_admitted.clear();
        self.transient_admitted.clear();
        if copy_free == crate::frame_graph::UploadMode::Mapped {
            for item in self.admitted.drain(..) {
                if item.1.is_some() {
                    self.kept_admitted.push(item);
                } else {
                    self.transient_admitted.push(item);
                }
            }
        } else {
            std::mem::swap(&mut self.transient_admitted, &mut self.admitted);
        }
    }

    pub(super) fn collect_members(&mut self, bucket: StorageBucket, atlas_idx: usize) {
        let members_in = match bucket {
            StorageBucket::Kept => &self.kept_admitted,
            StorageBucket::Transient => &self.transient_admitted,
        };
        self.members.clear();
        for (&(i, cache), &slot) in members_in.iter().zip(&self.dest_pack.slots) {
            if let Some(slot) = slot.filter(|s| s.atlas == atlas_idx) {
                self.members.push((i, cache, slot));
            }
        }
    }

    pub(super) fn pack_scratch(&mut self, limit: u32, packing: &mut ScratchPacking) {
        let shelf = super::square_width(&self.scratch_sizes, limit);
        pack_sizes_into(&self.scratch_sizes, limit, shelf, &mut self.scratch_pack);
        packing.settle(
            self.scratch_pack.packer.atlases(),
            limit,
            &mut self.scratch_extents,
        );
    }

    pub(super) fn fill_chain_blur_slice(&mut self, atlas_idx: usize) -> bool {
        self.emit.regions.clear();
        self.emit.chain_members.clear();
        for (&i, &slot) in self.chain_blurs.iter().zip(&self.scratch_pack.slots) {
            let Some(slot) = slot.filter(|s| s.atlas == atlas_idx) else {
                continue;
            };
            let item = &self.group[i];
            let rect = (slot.x, slot.y, item.scratch_size.0, item.scratch_size.1);
            self.emit.regions.push(BlurRegion {
                source: item.source_region,
                scratch: rect,
                dest: rect,
                blur: item.blur,
                read: None,
                input: BlurInput::Source,
            });
            self.emit.chain_members.push((i, rect));
        }
        !self.emit.regions.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.blurs.clear();
        self.group.clear();
        self.rest.clear();
        self.singletons.clear();
        self.pure_blurs.clear();
        self.outcomes.clear();
        self.flat_per_atlas.clear();
        self.kept_members.clear();
        self.kept_sources.clear();
        self.chain_blurs.clear();
        self.shaders.clear();
        self.admitted.clear();
        self.kept_admitted.clear();
        self.transient_admitted.clear();
        self.dest_sizes.clear();
        self.dest_atlases.clear();
        self.scratch_sizes.clear();
        self.scratch_extents.clear();
        self.members.clear();
        self.emit.clear();
        self.packing.clear_outputs();
    }

    // Moves every blur item sharing the next queued source texture into `group`
    // and returns that texture together with whether any member reads a region.
    pub(super) fn next_source_group(
        &mut self,
        work: &[EffectWork],
    ) -> Option<(Rc<OffscreenTarget>, bool)> {
        let source_atlas = Rc::clone(&work[self.blurs.first()?.work_index].surface.source.texture);
        self.group.clear();
        self.rest.clear();
        let mut needs_region = false;
        for item in self.blurs.drain(..) {
            let surface = &work[item.work_index].surface;
            if Rc::ptr_eq(&surface.source.texture, &source_atlas) {
                needs_region |= surface.region.is_some();
                self.group.push(item);
            } else {
                self.rest.push(item);
            }
        }
        std::mem::swap(&mut self.blurs, &mut self.rest);
        Some((source_atlas, needs_region))
    }

    // Loads packed atlas slot `atlas_index` from `singletons` into `group`.
    pub(super) fn take_packed_group(&mut self, atlas_index: usize) -> Rc<OffscreenTarget> {
        let (atlas, range) = (
            Rc::clone(&self.packing.atlases[atlas_index].0),
            self.packing.atlases[atlas_index].1.clone(),
        );
        self.group.clear();
        for &(index, region) in &self.packing.placements[range] {
            if let Some(mut item) = self.singletons[index].take() {
                item.source_region = region;
                self.group.push(item);
            }
        }
        atlas
    }
}

impl SurfaceRender {
    pub(super) fn source_rect(&self) -> (u32, u32, u32, u32) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "surface atlas regions hold non-negative pixel origins and extents"
        )]
        match self.region {
            Some(region) => (
                region.x as u32,
                region.y as u32,
                region.width as u32,
                region.height as u32,
            ),
            None => (0, 0, self.source.texture.width, self.source.texture.height),
        }
    }

    pub(super) fn pixel_size(&self) -> (u32, u32) {
        let (_, _, width, height) = self.source_rect();
        (width, height)
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "surface sources in their file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Whether the surface of `child`, a child of `layer`, comes from the
    // cache or is rendered, and whether a rendered one is kept; `gate`
    // makes a new node's source gate.
    pub(super) fn source_decision(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        plan: &SurfacePlan,
        gate: fn(LayerRasterCacheKey) -> AdmissionGate,
    ) -> SourceDecision {
        let key = plan.cache_key(child);
        if let Some(key) = key
            && let Some((texture, region, pixels)) =
                self.cached_source((layer, child), key, plan.width, plan.height)
        {
            return SourceDecision::Cached(plan.surface(
                CompositeSource {
                    texture,
                    content: SourceContent::retained(&key),
                },
                region,
                pixels,
            ));
        }
        SourceDecision::Render(
            key.filter(|key| {
                self.admits_source(child.node_id, *key, (plan.width, plan.height), gate)
            }),
        )
    }

    pub(super) fn render_planned_surface(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        plan: &SurfacePlan,
        retain: Option<LayerRasterCacheKey>,
        beneath: &Beneath<'_>,
        blur_batch: &mut BlurBatchScratch,
    ) -> Result<SurfaceRender, String> {
        let texture = if retain.is_some() {
            Rc::new(
                self.renderer
                    .acquire_retained_surface(plan.width, plan.height),
            )
        } else {
            self.acquire_transient("Layer Surface", plan.width, plan.height)
        };
        let child_page = Page {
            texture: Rc::clone(&texture),
            offset: [plan.surface_rect.x, plan.surface_rect.y],
            window: None,
        };
        self.renderer.frame_stats.record_isolated_layer_render(
            plan.width,
            plan.height,
            child.node_id,
            plan.surface_logical,
        );
        let mark = self.renderer.stand_in_mark();
        let kept = self.renderer.layer_cache.disk.mark();
        self.render_layer(
            layer.content(child),
            child_page,
            plan.surface_scale,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            beneath,
            blur_batch,
        )?;
        let pixels = self.retained_pixels_since(mark);
        let retained = retain.filter(|key| {
            self.retain_source(
                child.node_id,
                *key,
                Retained::surface(Rc::clone(&texture), pixels.clone()),
                None,
            )
        });
        if let Some(key) = retained {
            // a frame that draws the surface from the cache visits none of
            // the kept outputs drawn inside it
            self.renderer.layer_cache.disk.kept_around(key, kept);
        }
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

    // The child's surface through its effect: a shader drawn in the final
    // pass, or the surface the effect drew into, or, while the effect
    // compiles, the surface as it is and the effect it waits for.
    pub(super) fn surface_through_effect<'l>(
        &mut self,
        (child, effect): (&'l ChildLayer, Option<&'l RenderEffect>),
        surface: &SurfaceRender,
        snap: Point,
        z: usize,
        scale: f32,
        shown: DeviceRect,
    ) -> Result<ThroughEffect<'l>, String> {
        let Some(effect) = effect else {
            return Ok(ThroughEffect::plain(surface));
        };
        let drawn = match self
            .shader_effect_over_surface((child, surface, effect), (snap, z, scale, shown))?
        {
            Some(Some(composite)) => return Ok(ThroughEffect::Tail(composite)),
            Some(None) => None,
            None => self.effect_over_surface(child, surface, effect)?,
        };
        Ok(match drawn {
            Some(source) => ThroughEffect::Source {
                source,
                waiting: None,
            },
            None => ThroughEffect::Source {
                source: surface.source.clone(),
                waiting: Some(effect),
            },
        })
    }

    // The child's effect applied over its surface. Over a retained surface
    // the output is a pure function of the surface's content and the
    // effect, so it lives in the layer cache once the same output was
    // wanted two frames running: an animated effect over still content is
    // drawn afresh, and content that changes carries its effect with it.
    // None while the effect's pipelines compile. Out of line: most surfaces
    // carry no effect.
    #[inline(never)]
    fn effect_over_surface(
        &mut self,
        child: &ChildLayer,
        surface: &SurfaceRender,
        effect: &RenderEffect,
    ) -> Result<Option<CompositeSource>, String> {
        let layer_pixel_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        let source = &surface.source.texture;
        let (width, height) = surface.pixel_size();
        if !self.effect_draws_now(effect, (width, height)) {
            return Ok(None);
        }
        let content = surface.source.content.derived(&effect.render_hash());
        if let Some((node_id, key)) =
            shader_layers::surface_effect_cache_key(child, surface, effect, layer_pixel_rect)
        {
            if let Some(cached) = self.renderer.cached_layer(&key) {
                let texture = Rc::clone(&cached.texture);
                self.renderer
                    .frame_stats
                    .record_layer_cache_hit(&key, width, height);
                if let Some(gate) = self.renderer.gates.node(node_id, NodeGate::Effect) {
                    gate.hit(key);
                }
                return Ok(Some(CompositeSource { texture, content }));
            }
            self.renderer
                .frame_stats
                .record_layer_cache_miss(&key, width, height);
            // One that takes the GPU long is kept from its first draw.
            let gate = if self.effect_is_heavy(effect, (width, height)) {
                AdmissionGate::rendered
            } else {
                AdmissionGate::copied
            };
            let admits = self.renderer.gates.observe_node(
                (node_id, NodeGate::Effect),
                key,
                gate,
                &mut self.renderer.frame_txn,
            );
            if admits && self.renderer.layer_cache.fits(width, height) {
                let dest = Rc::new(self.renderer.acquire_retained_surface(width, height));
                let mark = self.renderer.stand_in_mark();
                self.apply_effect_into(
                    source,
                    &dest,
                    effect,
                    layer_pixel_rect,
                    EffectReads::default(),
                )?;
                let pixels = surface.pixels.with(&self.retained_pixels_since(mark));
                if self.renderer.stage_layer_insert(
                    key,
                    Retained::surface(Rc::clone(&dest), pixels),
                    None,
                ) {
                    self.renderer
                        .frame_txn
                        .stage_node_admission(node_id, NodeGate::Effect);
                }
                return Ok(Some(CompositeSource {
                    texture: dest,
                    content,
                }));
            }
        }
        let texture = self.apply_effect(
            source,
            effect,
            layer_pixel_rect,
            EffectReads::default(),
            "Layer Effect",
        )?;
        Ok(Some(CompositeSource { texture, content }))
    }

    // The retained surface under `key` of `child`, a child of `layer`. A
    // surface kept in place in an atlas serves only a child that
    // composites it flat: an effect reads its source texture whole.
    pub(super) fn cached_source(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        key: LayerRasterCacheKey,
        width: u32,
        height: u32,
    ) -> Option<(Rc<OffscreenTarget>, Option<DeviceRect>, RetainedPixels)> {
        let node_id = child.node_id;
        let (texture, region, pixels) = {
            let retained = self.renderer.cached_layer(&key).filter(|retained| {
                retained.region.is_none() || can_read_atlas_surface(layer, child)
            })?;
            (
                Rc::clone(&retained.texture),
                retained.region,
                retained.pixels.clone(),
            )
        };
        self.renderer
            .frame_stats
            .record_layer_cache_hit(&key, width, height);
        self.supersede_source(node_id, key);
        if let Some(gate) = self.source_gate(node_id) {
            gate.hit(key);
        }
        Some((texture, region, pixels))
    }

    /// Keeps `retained` under `key`; `transient` names the pool texture a
    /// surface kept in place in a frame's atlas returns to.
    pub(super) fn retain_source(
        &mut self,
        node_id: Option<NodeId>,
        key: LayerRasterCacheKey,
        retained: Retained,
        transient: Option<FrameTextureDescriptor>,
    ) -> bool {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "retained atlas regions hold non-negative pixel extents"
        )]
        let (width, height) = match retained.region {
            Some(region) => (region.width as u32, region.height as u32),
            None => (retained.texture.width, retained.texture.height),
        };
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&key, width, height);
        let inserted = self.renderer.stage_layer_insert(key, retained, transient);
        if inserted && let Some(node_id) = node_id {
            self.renderer
                .frame_txn
                .stage_node_admission(node_id, NodeGate::Source);
        }
        inserted
    }

    pub(super) fn source_gate(&mut self, node_id: Option<NodeId>) -> Option<&mut AdmissionGate> {
        node_id.and_then(|node_id| self.renderer.gates.node(node_id, NodeGate::Source))
    }

    pub(super) fn supersede_source(&mut self, node_id: Option<NodeId>, key: LayerRasterCacheKey) {
        let Some(previous) = self.source_gate(node_id).map(|gate| gate.key()) else {
            return;
        };
        if previous.draws_other_content(key) {
            self.renderer.stage_layer_remove(previous);
        }
    }

    pub(super) fn admits_source(
        &mut self,
        node_id: Option<NodeId>,
        key: LayerRasterCacheKey,
        (width, height): (u32, u32),
        gate: fn(LayerRasterCacheKey) -> AdmissionGate,
    ) -> bool {
        self.supersede_source(node_id, key);
        let admits = match node_id {
            None => true,
            Some(node_id) => self.renderer.gates.observe_node(
                (node_id, NodeGate::Source),
                key,
                gate,
                &mut self.renderer.frame_txn,
            ),
        };
        admits && self.renderer.layer_cache.fits(width, height)
    }

    // Copies compatible standalone surfaces into shared transient atlases so
    // effects over already-cached sources still batch with no extra passes,
    // storing the packed atlases and index ranges inside `scratch`.
    pub(super) fn pack_standalone_sources<'a>(
        &mut self,
        count: usize,
        source_at: impl Fn(usize) -> (&'a Rc<OffscreenTarget>, (u32, u32)),
        scratch: &mut SourcePackScratch,
    ) {
        scratch.clear_outputs();
        if count < 2 {
            return;
        }
        let limit = self.renderer.surface_atlases.limit();
        scratch.pending.clear();
        scratch.pending.extend(0..count);
        while scratch.pending.len() >= 2 {
            let prototype = source_at(scratch.pending[0]).0;
            scratch.compatible.clear();
            scratch.rest.clear();
            for &index in &scratch.pending {
                if copy_compatible(prototype, source_at(index).0) {
                    scratch.compatible.push(index);
                } else {
                    scratch.rest.push(index);
                }
            }
            std::mem::swap(&mut scratch.pending, &mut scratch.rest);
            if scratch.compatible.len() >= 2 {
                self.copy_sources_into_atlases(&source_at, limit, scratch);
            }
        }
    }

    fn copy_sources_into_atlases<'a>(
        &mut self,
        source_at: &impl Fn(usize) -> (&'a Rc<OffscreenTarget>, (u32, u32)),
        limit: u32,
        scratch: &mut SourcePackScratch,
    ) {
        scratch.sizes.clear();
        scratch
            .sizes
            .extend(scratch.compatible.iter().map(|&index| source_at(index).1));
        let shelf = self
            .renderer
            .surface_atlases
            .shelf_width(&scratch.sizes, limit);
        pack_sizes_into(&scratch.sizes, limit, shelf, &mut scratch.pack);
        for (atlas_idx, spec) in scratch.pack.packer.atlases().iter().enumerate() {
            scratch.members.clear();
            scratch.members.extend(
                scratch
                    .compatible
                    .iter()
                    .copied()
                    .zip(scratch.pack.slots.iter().copied())
                    .filter_map(|(index, slot)| {
                        slot.filter(|slot| slot.atlas == atlas_idx)
                            .map(|slot| (index, slot))
                    }),
            );
            if scratch.members.len() < 2 {
                continue;
            }
            let (width, height) = spec.padded_size(limit);
            let atlas = self.acquire_transient("Foreground Blur Source Atlas", width, height);
            if !copy_compatible(source_at(scratch.members[0].0).0, &atlas) {
                continue;
            }
            let start = scratch.placements.len();
            for &(index, slot) in &scratch.members {
                let (source, size) = source_at(index);
                self.recorder.copy_texture_region(TextureRegionCopy {
                    source,
                    source_origin: [0, 0],
                    dest: &atlas,
                    dest_origin: [slot.x, slot.y],
                    size: [size.0, size.1],
                });
                scratch
                    .placements
                    .push((index, (slot.x, slot.y, size.0, size.1)));
            }
            scratch
                .atlases
                .push((atlas, start..scratch.placements.len()));
        }
    }
}

// The parent page's pixels under a transformed child, mapped into the child's
// device space.
pub(super) fn projected_placement(
    (parent_rect, origin): (DeviceRect, [f32; 2]),
    child: &ChildLayer,
    scale: f32,
) -> Result<PagePlacement, String> {
    let snap = child
        .snap_anchor
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
    let surface_scale = scale * child.surface_scale;
    let child_device_to_parent_device = ProjectiveTransform::uniform_scale(1.0 / surface_scale)
        .then(child.transform)
        .then(ProjectiveTransform::translation(snap.x, snap.y))
        .then(ProjectiveTransform::uniform_scale(scale));
    let parent_device_to_page = ProjectiveTransform::translation(-origin[0], -origin[1]);
    let child_device_to_page = child_device_to_parent_device.then(parent_device_to_page);
    let page_to_child_device = child_device_to_page
        .inverse()
        .ok_or_else(|| "child transform is not invertible".to_string())?;
    let source_rect = Rect {
        x: parent_rect.x - origin[0],
        y: parent_rect.y - origin[1],
        width: parent_rect.width,
        height: parent_rect.height,
    };
    let row = page_to_child_device.matrix()[2];
    let denominators = ProjectiveTransform::identity()
        .map_rect(source_rect)
        .map(|[x, y]| row[0] * x + row[1] * y + row[2]);
    let bounded = denominators.iter().all(|&w| w > f32::EPSILON)
        || denominators.iter().all(|&w| w < -f32::EPSILON);
    let bounds = bounded.then(|| quad_device_bounds(page_to_child_device.map_rect(source_rect)));
    Ok(PagePlacement::Projected {
        bounds,
        inverse: child_device_to_page.matrix(),
    })
}
