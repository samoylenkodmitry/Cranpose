// A child's surface: from the layer cache, or rendered and kept there.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;

use super::{
    AtlasPlacement, Beneath, CompositeSource, FrameExecutor, Page, SourceDecision, SurfacePlan,
    SurfaceRender, can_read_atlas_surface, pack_sizes,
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

pub(super) type PackedSourceAtlas = (Rc<OffscreenTarget>, Vec<(usize, (u32, u32, u32, u32))>);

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
    // effects over already-cached sources still batch with no extra passes.
    pub(super) fn pack_standalone_sources(
        &mut self,
        sources: &[(&Rc<OffscreenTarget>, (u32, u32))],
    ) -> Vec<PackedSourceAtlas> {
        let limit = self.renderer.surface_atlases.limit();
        let mut pending: Vec<usize> = (0..sources.len()).collect();
        let mut packed = Vec::new();
        while pending.len() >= 2 {
            let prototype = sources[pending[0]].0;
            let mut compatible = Vec::with_capacity(pending.len());
            let mut rest = Vec::new();
            for index in pending {
                if copy_compatible(prototype, sources[index].0) {
                    compatible.push(index);
                } else {
                    rest.push(index);
                }
            }
            pending = rest;
            if compatible.len() >= 2 {
                self.copy_sources_into_atlases(sources, &compatible, limit, &mut packed);
            }
        }
        packed
    }

    fn copy_sources_into_atlases(
        &mut self,
        sources: &[(&Rc<OffscreenTarget>, (u32, u32))],
        compatible: &[usize],
        limit: u32,
        packed: &mut Vec<PackedSourceAtlas>,
    ) {
        let sizes: Vec<(u32, u32)> = compatible.iter().map(|&index| sources[index].1).collect();
        let shelf = self.renderer.surface_atlases.shelf_width(&sizes, limit);
        let (packer, slots) = pack_sizes(&sizes, limit, shelf);
        for (atlas_idx, spec) in packer.atlases.iter().enumerate() {
            let members: Vec<(usize, AtlasPlacement)> = compatible
                .iter()
                .copied()
                .zip(slots.iter().copied())
                .filter_map(|(index, slot)| {
                    slot.filter(|slot| slot.atlas == atlas_idx)
                        .map(|slot| (index, slot))
                })
                .collect();
            if members.len() < 2 {
                continue;
            }
            let (width, height) = spec.padded_size(limit);
            let atlas = self.acquire_transient("Foreground Blur Source Atlas", width, height);
            if !copy_compatible(sources[members[0].0].0, &atlas) {
                continue;
            }
            let mut placements = Vec::with_capacity(members.len());
            for (index, slot) in members {
                let (source, size) = sources[index];
                self.recorder.copy_texture_region(TextureRegionCopy {
                    source,
                    source_origin: [0, 0],
                    dest: &atlas,
                    dest_origin: [slot.x, slot.y],
                    size: [size.0, size.1],
                });
                placements.push((index, (slot.x, slot.y, size.0, size.1)));
            }
            packed.push((atlas, placements));
        }
    }
}
