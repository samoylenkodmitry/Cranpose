// A child's surface: from the layer cache, or rendered and kept there.

use std::{ops::Range, rc::Rc};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;

use super::{
    AtlasPlacement, Beneath, CompositeSource, FrameExecutor, Page, SourceDecision, SurfacePlan,
    SurfaceRender, can_read_atlas_surface,
    effect_batch::{BlurWorkItem, EffectWork},
    surface_atlas::{PackScratch, pack_sizes_into},
};
use crate::{
    collect::ChildLayer,
    draw_pass::SourceContent,
    frame_graph::{
        FrameCommandRecorder, FrameTextureDescriptor, TextureRegionCopy, copy_compatible,
    },
    layer_cache::Retained,
    offscreen::OffscreenTarget,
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

// Reused scratch storage for grouping foreground blur items across frames.
#[derive(Default)]
pub(crate) struct BlurBatchScratch {
    pub(super) blurs: Vec<BlurWorkItem>,
    pub(super) group: Vec<BlurWorkItem>,
    pub(super) rest: Vec<BlurWorkItem>,
    pub(super) singletons: Vec<Option<BlurWorkItem>>,
    pub(super) pure_blurs: Vec<usize>,
    pub(super) chain_blurs: Vec<usize>,
    pub(super) packing: SourcePackScratch,
}

impl BlurBatchScratch {
    pub(super) fn clear(&mut self) {
        self.blurs.clear();
        self.group.clear();
        self.rest.clear();
        self.singletons.clear();
        self.pure_blurs.clear();
        self.chain_blurs.clear();
        self.packing.clear_outputs();
    }

    // Moves every blur item sharing the next queued source texture into `group`
    // and returns that texture together with whether any member reads a region.
    pub(super) fn next_source_group(
        &mut self,
        work: &[EffectWork<'_>],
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
            && let Some(retained) = self.cached_source((layer, child), key, plan.width, plan.height)
        {
            return SourceDecision::Cached(plan.surface(
                CompositeSource {
                    texture: retained.texture,
                    content: SourceContent::retained(&key),
                },
                retained.region,
                retained.pixels,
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

    // The retained surface under `key` of `child`, a child of `layer`. A
    // surface kept in place in an atlas serves only a child that
    // composites it flat: an effect reads its source texture whole.
    pub(super) fn cached_source(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        key: LayerRasterCacheKey,
        width: u32,
        height: u32,
    ) -> Option<Retained> {
        let node_id = child.node_id;
        let retained = self
            .renderer
            .cached_layer(&key)
            .filter(|retained| retained.region.is_none() || can_read_atlas_surface(layer, child))?;
        self.renderer
            .frame_stats
            .record_layer_cache_hit(&key, width, height);
        self.supersede_source(node_id, key);
        if let Some(gate) = self.source_gate(node_id) {
            gate.hit(key);
        }
        Some(retained)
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
