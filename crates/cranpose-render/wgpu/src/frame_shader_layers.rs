// Layers a runtime shader draws over their content in the pass beneath,
// and layers drawn by their shader alone.

use std::rc::Rc;

use cranpose_core::NodeId;
use cranpose_render_common::{
    graph::{CachePolicy, ProjectiveTransform},
    raster_cache::{LayerRasterCacheKey, RasterScale},
};
use cranpose_ui_graphics::{
    BlendMode, MAX_SUBSTRATES, Point, Rect, RenderEffect, RenderHash, RuntimeShader,
};

use super::{
    AtlasPlacement, ChildFrame, ChildLayer, CompositeSlot, CompositeSource, DeviceRect,
    FrameExecutor, ResolvedComposite, SourceContent, SurfaceBudget, SurfacePlan, SurfaceRender,
    TRANSPARENT_SOURCE, child_composite_support, child_surface_rect, draws_nothing, expand_rect,
    grid_rounded_mask, layer_pixel_rect, placeholder_mask, projected_child_composite,
};
use crate::{
    effect_renderer::{EffectReads, QuadPlacement, RoundedCompositeMask, ShaderCompositeBatchItem},
    frame_graph::FrameCommandRecorder,
    kept_pixels::disk_key,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::{
        admission_gate::{AdmissionGate, NodeGate},
        transparent_sources::TransparentInput,
    },
    scenes::SceneView,
};

const FOREGROUND_BAKED_DOMAIN: u64 = 0x4647_5348_4144_4552;

pub(super) fn foreground_shader_content(
    child: &ChildLayer,
    base: SourceContent,
    effect_hash: u64,
    dest: Option<DeviceRect>,
) -> SourceContent {
    if let (Some(input_hash), Some(dest)) = (base.retained_hash(), dest)
        && child.corner_radii.is_none()
        && child.blend_mode == BlendMode::SrcOver
    {
        return SourceContent::baked_backdrop(
            &(
                FOREGROUND_BAKED_DOMAIN,
                input_hash,
                effect_hash,
                dest.width.to_bits(),
                dest.height.to_bits(),
            ),
            [dest.x, dest.y],
            child.alpha,
        );
    }
    base.derived(&effect_hash)
}

fn layer_effect_cache_key(
    child: &ChildLayer,
    input: u64,
    layer_rect: [f32; 4],
    surface_scale: f32,
    pixel_size: (u32, u32),
    effect: &RenderEffect,
) -> Option<(NodeId, LayerRasterCacheKey)> {
    let node_id = child.node_id?;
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
        pixel_size,
        RasterScale::from_scale(surface_scale),
    );
    Some((node_id, key))
}

pub(super) fn surface_effect_cache_key(
    child: &ChildLayer,
    surface: &SurfaceRender,
    effect: &RenderEffect,
    layer_rect: [f32; 4],
) -> Option<(NodeId, LayerRasterCacheKey)> {
    let input = surface.source.content.retained_hash()?;
    layer_effect_cache_key(
        child,
        input,
        layer_rect,
        surface.scale,
        surface.pixel_size(),
        effect,
    )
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

#[expect(clippy::multiple_inherent_impl, reason = "shader layers in their file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Whether a shader-only layer can run inside a shared shader atlas pass
    // and composite onto its parent with any alpha, rounded clip, or blend mode.
    pub(super) fn shader_only_atlas_eligible(&mut self, shader: &RuntimeShader) -> bool {
        shader.substrates().is_empty()
            && self
                .renderer
                .effect_renderer
                .shader_cache
                .position_independent(shader)
    }

    // Whether a child's runtime shader can draw over `size` pixels in the
    // final pass over the child's content: the shader must apply the child's
    // clip and alpha itself unless the child has neither, and the GPU must be
    // done with it in one submit.
    pub(super) fn shader_tail_composites(
        &mut self,
        child: &ChildLayer,
        shader: &RuntimeShader,
        size: (u32, u32),
    ) -> bool {
        let plain = child.alpha >= 1.0 && child.corner_radii.is_none();
        child.blend_mode == BlendMode::SrcOver
            && (plain || shader.batched_source())
            && self.shader_only_atlas_eligible(shader)
            && !self.is_heavy(shader, size)
    }

    pub(super) fn is_heavy(&mut self, shader: &RuntimeShader, size: (u32, u32)) -> bool {
        let cache = &mut self.renderer.effect_renderer.shader_cache;
        cache.is_heavy(shader, size)
    }

    // Whether a shader of `effect` over `size` pixels takes the GPU too long
    // for one submit.
    pub(super) fn effect_is_heavy(&mut self, effect: &RenderEffect, size: (u32, u32)) -> bool {
        match effect {
            RenderEffect::Shader { shader } => self.is_heavy(shader, size),
            RenderEffect::Chain { first, second } => {
                self.effect_is_heavy(first, size) || self.effect_is_heavy(second, size)
            }
            _ => false,
        }
    }

    // Whether the effect of `child`, a child of `layer` at `scale`, takes the
    // GPU so long that the child resolves alone, in no batch.
    pub(super) fn child_is_heavy(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        scale: f32,
    ) -> bool {
        layer.effect(child).is_some_and(|effect| {
            effect.contains_runtime_shader()
                && self.shader_child_is_heavy((layer, child), effect, scale)
        })
    }

    // Out of line: most effects hold no shader.
    #[inline(never)]
    fn shader_child_is_heavy(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        effect: &RenderEffect,
        scale: f32,
    ) -> bool {
        child_surface_rect((layer, child), scale).is_some_and(|rect| {
            let rect = DeviceRect::from_logical(rect, scale * child.surface_scale);
            self.effect_is_heavy(effect, rect.snap_out().pixel_size())
        })
    }

    /// The child's shader drawn in the final pass over its surface: `None`
    /// when it does not draw that way, no composite while its pipeline
    /// compiles.
    pub(super) fn shader_tail_over_surface(
        &mut self,
        (child, effect): (&ChildLayer, &RenderEffect),
        surface: &SurfaceRender,
        snap: Point,
        z: usize,
        scale: f32,
        visible: DeviceRect,
    ) -> Option<Option<ResolvedComposite>> {
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        let dest = surface.grid_dest?;
        let visible = dest.intersect(visible)?;
        let source_size = surface.pixel_size();
        if !self.shader_tail_composites(child, shader, source_size) {
            return None;
        }
        if surface.region.is_some() && !shader.batched_source() {
            return None;
        }
        let layer_pixel_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        if !self.effect_draws_now(effect, source_size) {
            return Some(None);
        }
        let mut source = surface.source.clone();
        source.content =
            foreground_shader_content(child, source.content, effect.render_hash(), Some(dest));
        let slot = CompositeSlot {
            z,
            source,
            dest,
            visible,
        };
        Some(Some(slot.shader_tail(
            child,
            shader,
            layer_pixel_rect,
            surface.region.map(DeviceRect::tuple),
            grid_rounded_mask(child, snap, scale),
        )))
    }

    pub(super) fn encode_shader_atlas<'a, I>(
        &mut self,
        atlas: &OffscreenTarget,
        label: &'static str,
        load_op: wgpu::LoadOp<wgpu::Color>,
        items: I,
    ) -> Result<RetainedPixels, String>
    where
        I: IntoIterator<Item = ShaderCompositeBatchItem<'a>>,
        I::IntoIter: Clone,
    {
        let mark = self.renderer.stand_in_mark();
        let mut draw_items = items.into_iter();
        let mut prepare_items = draw_items.clone();
        let passes = self.renderer.effect_renderer.encode_shader_atlas_pass(
            self.recorder,
            &self.renderer.device,
            atlas,
            (label, load_op),
            [&mut prepare_items, &mut draw_items],
        )?;
        self.recorder.record_passes(passes);
        Ok(self.retained_pixels_since(mark))
    }

    fn cached_shader_composite(
        &mut self,
        child: &ChildLayer,
        (node_id, key): (NodeId, LayerRasterCacheKey),
        (base, effect, dest, visible, size): (
            SourceContent,
            &RenderEffect,
            DeviceRect,
            DeviceRect,
            (u32, u32),
        ),
        (snap, scale): (Point, f32),
    ) -> Option<ResolvedComposite> {
        let (texture, region) = {
            let cached = self.renderer.cached_layer(&key)?;
            (Rc::clone(&cached.texture), cached.region)
        };
        self.renderer
            .frame_stats
            .record_layer_cache_hit(&key, size.0, size.1);
        if let Some(gate) = self.renderer.gates.node(node_id, NodeGate::Effect) {
            gate.hit(key);
        }
        let content = foreground_shader_content(child, base, effect.render_hash(), Some(dest));
        Some(
            CompositeSlot {
                z: child.z_index,
                source: CompositeSource { texture, content },
                dest,
                visible,
            }
            .grid_child(child, region, snap, scale),
        )
    }

    pub(super) fn try_cached_direct_shader_effect(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        plan: &SurfacePlan,
        snap: Point,
        shown: DeviceRect,
        visible: DeviceRect,
        scale: f32,
    ) -> Option<ResolvedComposite> {
        let effect = layer.effect(child)?;
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !shader.substrates().is_empty()
            || !self
                .renderer
                .effect_renderer
                .shader_cache
                .position_independent(shader)
        {
            return None;
        }
        let dest = plan.grid_dest?;
        let source_key = plan.cache_key(child)?;
        let base = SourceContent::retained(&source_key);
        let input = base.retained_hash()?;
        let layer_rect = layer_pixel_rect(child, plan.surface_rect, plan.surface_scale);
        let cache_key = layer_effect_cache_key(
            child,
            input,
            layer_rect,
            plan.surface_scale,
            (plan.width, plan.height),
            effect,
        )?;
        self.cached_shader_composite(
            child,
            cache_key,
            (
                base,
                effect,
                dest,
                dest.intersect(shown).unwrap_or(visible),
                (plan.width, plan.height),
            ),
            (snap, scale),
        )
    }

    pub(super) fn resolve_standalone_shader_shortcut(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        (z, scale): (usize, f32),
        frame: &ChildFrame,
        (shown, visible): (DeviceRect, DeviceRect),
    ) -> Option<Option<ResolvedComposite>> {
        if let Some(composite) = self.shader_only_child((layer, child), z, scale, frame, visible) {
            return Some(composite);
        }
        if !matches!(layer.effect(child), Some(RenderEffect::Shader { .. })) {
            return None;
        }
        let plan = SurfacePlan::of(
            (layer, child),
            scale,
            frame.grid,
            shown,
            self.surface_budget(),
        )?;
        self.try_cached_direct_shader_effect(
            (layer, child),
            &plan,
            frame.snap,
            shown,
            visible,
            scale,
        )
        .map(Some)
    }

    pub(super) fn can_batch_foreground_shader(
        &mut self,
        surface: &SurfaceRender,
        shader: &RuntimeShader,
    ) -> bool {
        shader.substrates().is_empty()
            && (surface.region.is_none() || shader.batched_source())
            && self.shader_only_atlas_eligible(shader)
            && !self.is_heavy(shader, surface.pixel_size())
    }

    pub(super) fn should_bake_foreground_shader(
        &mut self,
        surface: &SurfaceRender,
        shader: &RuntimeShader,
        cache_key: Option<(NodeId, LayerRasterCacheKey)>,
    ) -> bool {
        let Some((node_id, key)) = cache_key else {
            return false;
        };
        if !matches!(surface.pixels, RetainedPixels::Final)
            || !self.can_batch_foreground_shader(surface, shader)
        {
            return false;
        }
        if !self
            .renderer
            .effect_renderer
            .shader_cache
            .is_ready_without_queueing(shader)
        {
            return false;
        }
        let (width, height) = surface.pixel_size();
        if !self.renderer.layer_cache.fits(width, height) {
            return false;
        }
        self.renderer.gates.observe_node(
            (node_id, NodeGate::Effect),
            key,
            AdmissionGate::resting_shader,
            &mut self.renderer.frame_txn,
        )
    }

    pub(super) fn try_cached_surface_effect_composite(
        &mut self,
        child: &ChildLayer,
        surface: &SurfaceRender,
        effect: &RenderEffect,
        snap: Point,
        shown: DeviceRect,
        scale: f32,
    ) -> Option<ResolvedComposite> {
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !self.can_batch_foreground_shader(surface, shader) {
            return None;
        }
        let dest = surface.grid_dest?;
        let layer_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        let cache_key = surface_effect_cache_key(child, surface, effect, layer_rect)?;
        self.cached_shader_composite(
            child,
            cache_key,
            (
                surface.source.content,
                effect,
                dest,
                dest.intersect(shown).unwrap_or(dest),
                surface.pixel_size(),
            ),
            (snap, scale),
        )
    }

    // Out of line: most surfaces carry no effect.
    #[inline(never)]
    pub(super) fn shader_effect_over_surface(
        &mut self,
        (child, surface, effect): (&ChildLayer, &SurfaceRender, &RenderEffect),
        (snap, z, scale, shown): (Point, usize, f32, DeviceRect),
    ) -> Result<Option<Option<ResolvedComposite>>, String> {
        let RenderEffect::Shader { shader } = effect else {
            return Ok(None);
        };
        if let Some(cached) =
            self.try_cached_surface_effect_composite(child, surface, effect, snap, shown, scale)
        {
            return Ok(Some(Some(cached)));
        }
        if surface.region.is_none()
            && let Some(dest) = surface.grid_dest
            && let Some(visible) = dest.intersect(shown)
        {
            let layer_rect = layer_pixel_rect(child, surface.rect, surface.scale);
            let size = surface.pixel_size();
            let cache_key = surface_effect_cache_key(child, surface, effect, layer_rect);
            if let Some((node_id, key)) = cache_key
                && self.should_bake_foreground_shader(surface, shader, cache_key)
            {
                let dest_tex = Rc::new(self.renderer.acquire_retained_surface(size.0, size.1));
                let mark = self.renderer.stand_in_mark();
                self.apply_effect_into(
                    &surface.source.texture,
                    &dest_tex,
                    effect,
                    layer_rect,
                    EffectReads::default(),
                )?;
                let pixels = surface.pixels.with(&self.retained_pixels_since(mark));
                self.stage_retained_effect(
                    (node_id, key),
                    Retained::surface(Rc::clone(&dest_tex), pixels),
                    None,
                    super::effect_batch::SourceRetirement::Retire,
                );
                let content = foreground_shader_content(
                    child,
                    surface.source.content,
                    effect.render_hash(),
                    Some(dest),
                );
                return Ok(Some(Some(
                    CompositeSlot {
                        z,
                        source: CompositeSource {
                            texture: dest_tex,
                            content,
                        },
                        dest,
                        visible,
                    }
                    .grid_child(child, None, snap, scale),
                )));
            }
        }
        Ok(self.shader_tail_over_surface((child, effect), surface, snap, z, scale, shown))
    }

    // A child that draws only its shader, composited without a surface of
    // its own: `None` when the child is not one, and no composite while its
    // shader compiles without a placeholder. An `Offscreen` shader-only child
    // under an axis-aligned downscale reuses the kept texture at the parent's
    // scale and composites it through its transform with linear filtering.
    pub(super) fn shader_only_child(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        z: usize,
        scale: f32,
        frame: &ChildFrame,
        visible: DeviceRect,
    ) -> Option<Option<ResolvedComposite>> {
        let effect = layer.effect(child)?;
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !draws_nothing(layer.content(child)) || !self.shader_only_atlas_eligible(shader) {
            return None;
        }
        let budget = self.surface_budget();
        let place = shader_only_place(
            (layer, child),
            effect,
            shader,
            scale,
            frame,
            visible,
            budget,
        )?;
        let (layer_pixel_rect, rounded_mask) = (place.layer_pixel_rect, place.rounded_mask);
        if child.cache_policy == CachePolicy::Offscreen
            && let Some(kept) = self.kept_shader_output(child, effect, shader, &place)
        {
            return Some(kept);
        }
        if !self.shader_tail_composites(child, shader, place.size) {
            return None;
        }
        if !self.shader_draws_or_paces(effect, shader, place.size, 1) {
            return Some(self.shader_placeholder(child, shader, &place));
        }
        let ShaderPlacement::Grid(dest) = place.placement else {
            return None;
        };
        let input = self.transparent_input(shader);
        let source = (self.renderer).transparent_source(self.recorder, place.size, input);
        let slot = CompositeSlot {
            z,
            source: CompositeSource {
                texture: source,
                content: SourceContent::retained(&TRANSPARENT_SOURCE),
            },
            dest,
            visible: place.visible,
        };
        Some(Some(slot.shader_tail(
            child,
            shader,
            layer_pixel_rect,
            None,
            rounded_mask,
        )))
    }

    // Whether `shader` draws now, or must wait while its pipeline compiles.
    // Under a fresh fill limit, unready shaders count against the span budget
    // so cold starts never queue a burst of background compiles simultaneously.
    pub(super) fn shader_draws_or_paces(
        &mut self,
        effect: &RenderEffect,
        shader: &RuntimeShader,
        source_size: (u32, u32),
        budget_pixels: u64,
    ) -> bool {
        let cache = &self.renderer.effect_renderer.shader_cache;
        if cache.is_ready_without_queueing(shader) && !cache.is_planned_blind(shader) {
            return true;
        }
        let already_queued = self.renderer.effect_renderer.shader_cache.is_queued(shader);
        if !already_queued
            && let Some(deferral) = self
                .renderer
                .layer_cache
                .fills
                .compile_deferral(budget_pixels)
        {
            let stats = &self.renderer.frame_stats;
            self.renderer.pipelines.note_deferred_fill(stats, deferral);
            return false;
        }
        if !self.effect_draws_now(effect, source_size) {
            if !already_queued {
                self.renderer
                    .layer_cache
                    .fills
                    .note_compiling(budget_pixels);
            }
            return false;
        }
        true
    }

    // The transparent input of a layer that `shader` alone draws.
    pub(super) fn transparent_input(&mut self, shader: &RuntimeShader) -> TransparentInput {
        let cache = &mut self.renderer.effect_renderer.shader_cache;
        if cache.sizes_input(shader) {
            TransparentInput::Sized
        } else {
            TransparentInput::Texel
        }
    }

    // The placeholder of a layer its shader alone draws, over the layer's
    // place, or nothing for a shader without one.
    pub(super) fn shader_placeholder(
        &mut self,
        child: &ChildLayer,
        shader: &RuntimeShader,
        place: &ShaderPlace,
    ) -> Option<ResolvedComposite> {
        let placeholder = shader.placeholder()?;
        let layer = match place.placement {
            ShaderPlacement::Grid(dest) => {
                let [x, y, width, height] = place.layer_pixel_rect;
                DeviceRect {
                    x: dest.x + x,
                    y: dest.y + y,
                    width,
                    height,
                }
            }
            ShaderPlacement::Projected { dest } => dest,
        };
        let mask = placeholder_mask(placeholder, layer, place.scale).or(place.rounded_mask);
        Some(self.placeholder_fill(
            placeholder.color,
            place.z,
            layer,
            place.visible,
            child.alpha,
            mask,
        ))
    }

    pub(super) fn restore_kept_shader(
        &mut self,
        child: &ChildLayer,
        place: &ShaderPlace,
        key: LayerRasterCacheKey,
        stored_key: u64,
    ) -> Option<Option<ResolvedComposite>> {
        let (width, height) = place.size;
        let kept = Rc::new(self.renderer.acquire_retained_surface(width, height));
        let stats = self.renderer.layer_cache.disk.encode_restore(
            self.recorder,
            &self.renderer.queue,
            stored_key,
            &kept,
        )?;
        self.renderer.layer_cache.fills.note_disk_upload();
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&key, width, height);
        self.renderer.frame_stats.record_command_stats(stats);
        let retained = Retained::surface(Rc::clone(&kept), RetainedPixels::Final);
        self.renderer.stage_layer_insert(key, retained, None);
        Some(composite_kept_shader(child, place, key, kept, None))
    }

    // The output of a layer its shader alone draws, which the app draws
    // offscreen: from the layer cache, or drawn into it from its first
    // frame while the frame's fills allow. Past them the layer shows its
    // placeholder, or nothing, until a later frame fills it. `None` when
    // the output cannot be kept and draws over the page.
    pub(super) fn kept_shader_output(
        &mut self,
        child: &ChildLayer,
        effect: &RenderEffect,
        shader: &RuntimeShader,
        place: &ShaderPlace,
    ) -> Option<Option<ResolvedComposite>> {
        let (width, height) = place.size;
        let key = kept_shader_key(effect, place);
        if let Some(cached) = self.renderer.cached_layer(&key) {
            let (texture, region) = (Rc::clone(&cached.texture), cached.region);
            self.renderer
                .frame_stats
                .record_layer_cache_hit(&key, width, height);
            return Some(composite_kept_shader(child, place, key, texture, region));
        }
        if !self.renderer.layer_cache.fits(width, height) {
            return None;
        }
        // an earlier launch's pixels upload in place of a fill, without
        // compiling the shader that drew them
        let stored_key = disk_key(&key);
        let pixels = u64::from(width) * u64::from(height);
        let format = self.renderer.pipelines.composition_format;
        if self
            .renderer
            .layer_cache
            .disk
            .has_ready(stored_key, place.size, format)
            && let Some(composite) = self.restore_kept_shader(child, place, key, stored_key)
        {
            return Some(composite);
        }
        if let Some(deferral) = self.renderer.layer_cache.fills.deferral(pixels) {
            let stats = &self.renderer.frame_stats;
            self.renderer.pipelines.note_deferred_fill(stats, deferral);
            return Some(self.shader_placeholder(child, shader, place));
        }
        if !self.shader_draws_or_paces(effect, shader, place.size, pixels) {
            return Some(self.shader_placeholder(child, shader, place));
        }
        let input = self.transparent_input(shader);
        let source = (self.renderer).transparent_source(self.recorder, (width, height), input);
        let heavy = self.is_heavy(shader, place.size);
        if heavy
            && let Some(painted) = self.painted_kept_shader((child, effect), place, key, &source)
        {
            return Some(painted);
        }
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&key, width, height);
        let kept = Rc::new(self.renderer.acquire_retained_surface(width, height));
        let mark = self.renderer.stand_in_mark();
        self.apply_effect_into(
            &source,
            &kept,
            effect,
            place.layer_pixel_rect,
            EffectReads::default(),
        )
        .ok()?;
        self.renderer.layer_cache.fills.spend(pixels);
        let held = self.retained_pixels_since(mark);
        let final_pixels = held.is_final();
        self.renderer
            .stage_layer_insert(key, Retained::surface(Rc::clone(&kept), held), None);
        if final_pixels {
            let gpu = (&*self.renderer.device, &*self.renderer.queue);
            self.renderer.layer_cache.disk.drew(gpu, key);
            if heavy && let Some(node) = child.node_id {
                self.keep_whole_painting(node, key, place.surface_rect);
            }
        }
        Some(composite_kept_shader(child, place, key, kept, None))
    }
}

pub(super) fn kept_shader_key(effect: &RenderEffect, place: &ShaderPlace) -> LayerRasterCacheKey {
    let [x, y, width, height] = place.layer_pixel_rect;
    // keyed by what it draws, so layers that draw the same share it
    LayerRasterCacheKey::layer_effect(
        None,
        NO_INPUT,
        effect.render_hash(),
        Rect {
            x,
            y,
            width,
            height,
        },
        place.size,
        RasterScale::from_scale(place.scale),
    )
}

pub(super) fn shader_only_place(
    (layer, child): (SceneView<'_>, &ChildLayer),
    effect: &RenderEffect,
    shader: &RuntimeShader,
    scale: f32,
    frame: &ChildFrame,
    visible: DeviceRect,
    budget: SurfaceBudget,
) -> Option<ShaderPlace> {
    let flat = layer.mesh(child).is_empty();
    let downscaled_offscreen =
        frame.translation.is_none() && flat && can_project_kept_shader(child);
    let projected_transient =
        frame.translation.is_none() && flat && can_project_transient_shader(child);
    if frame.translation.is_none() && !downscaled_offscreen && !projected_transient {
        return None;
    }
    let support =
        child_composite_support(child, shader.output_support(), frame.snap, scale, visible)?;
    let surface_scale = if projected_transient {
        scale * child.surface_scale
    } else {
        scale
    };
    let surface_logical = if downscaled_offscreen {
        let padding = effect.input_padding() + effect.output_padding();
        let rect = expand_rect(child.local_bounds, padding);
        (rect.width > 0.0 && rect.height > 0.0).then_some(rect)?
    } else {
        child_surface_rect((layer, child), scale)?
    };
    let child_rect = DeviceRect::from_logical(surface_logical, surface_scale).snap_out();
    let (surface_rect, placement, pixel_rect) = if let Some(translation) = frame.translation {
        let mut pixel_rect = layer_pixel_rect(child, child_rect, surface_scale);
        let exact_x = child_rect.x + translation.x * scale;
        let exact_y = child_rect.y + translation.y * scale;
        let dest_x = exact_x.round();
        let dest_y = exact_y.round();
        if child.cache_policy != CachePolicy::Offscreen {
            pixel_rect[0] += exact_x - dest_x;
            pixel_rect[1] += exact_y - dest_y;
        }
        (
            child_rect,
            ShaderPlacement::Grid(DeviceRect {
                x: dest_x,
                y: dest_y,
                width: child_rect.width,
                height: child_rect.height,
            }),
            pixel_rect,
        )
    } else if let Some(grid) = frame.grid.filter(|_| projected_transient) {
        let offset = Point::new(grid.x * scale, grid.y * scale);
        let dest = child_rect.translated(offset).snap_out();
        let surface_rect = dest.translated(Point::new(-offset.x, -offset.y));
        let pixel_rect = layer_pixel_rect(child, surface_rect, surface_scale);
        (surface_rect, ShaderPlacement::Grid(dest), pixel_rect)
    } else {
        (
            child_rect,
            ShaderPlacement::Projected { dest: frame.dest },
            layer_pixel_rect(child, child_rect, surface_scale),
        )
    };
    let (width, height) = surface_rect.pixel_size();
    if !budget.holds((width, height)) {
        return None;
    }
    Some(ShaderPlace {
        z: child.z_index,
        surface_rect,
        surface_scale,
        placement,
        visible: support,
        layer_pixel_rect: pixel_rect,
        size: (width, height),
        scale,
        snap: frame.snap,
        rounded_mask: grid_rounded_mask(child, frame.snap, scale),
    })
}

fn can_project_kept_shader(child: &ChildLayer) -> bool {
    child.cache_policy == CachePolicy::Offscreen
        && child.corner_radii.is_none()
        && axis_aligned_downscale(child.transform)
}

fn can_project_transient_shader(child: &ChildLayer) -> bool {
    child.cache_policy != CachePolicy::Offscreen
}

pub(super) fn composite_kept_shader(
    child: &ChildLayer,
    place: &ShaderPlace,
    key: LayerRasterCacheKey,
    texture: Rc<OffscreenTarget>,
    region: Option<DeviceRect>,
) -> Option<ResolvedComposite> {
    composite_shader_atlas_output(child, place, SourceContent::retained(&key), texture, region)
}

pub(super) fn composite_shader_atlas_output(
    child: &ChildLayer,
    place: &ShaderPlace,
    content: SourceContent,
    texture: Rc<OffscreenTarget>,
    region: Option<DeviceRect>,
) -> Option<ResolvedComposite> {
    let source = CompositeSource { texture, content };
    match place.placement {
        ShaderPlacement::Grid(dest) => Some(
            CompositeSlot {
                z: place.z,
                source,
                dest,
                visible: place.visible,
            }
            .grid_child(child, region, place.snap, place.scale),
        ),
        ShaderPlacement::Projected { .. } => {
            let surface = SurfaceRender {
                source: source.clone(),
                rect: place.surface_rect,
                scale: place.surface_scale,
                grid_dest: None,
                region,
                pixels: RetainedPixels::Final,
                // A shader draws the layer.
                flat: false,
            };
            projected_child_composite(
                child,
                place.z,
                source,
                &surface,
                place.snap,
                place.scale,
                place.visible,
            )
        }
    }
}

// Whether `transform` is an axis-aligned downscale (or unit scale) plus
// translation with no rotation, shear, or perspective.
pub(super) fn axis_aligned_downscale(transform: ProjectiveTransform) -> bool {
    let [[a, b, _], [c, d, _], [p, q, w]] = transform.matrix();
    const EPS: f32 = 1e-4;
    b.abs() <= EPS
        && c.abs() <= EPS
        && p.abs() <= EPS
        && q.abs() <= EPS
        && (w - 1.0).abs() <= EPS
        && a > EPS
        && d > EPS
        && a <= 1.0 + EPS
        && d <= 1.0 + EPS
}

// How a shader-only layer composites onto its parent page.
#[derive(Clone, Copy)]
pub(super) enum ShaderPlacement {
    Grid(DeviceRect),
    Projected { dest: DeviceRect },
}

// Where a layer that its shader alone draws goes.
#[derive(Clone, Copy)]
pub(super) struct ShaderPlace {
    pub(super) z: usize,
    pub(super) surface_rect: DeviceRect,
    pub(super) surface_scale: f32,
    pub(super) placement: ShaderPlacement,
    pub(super) visible: DeviceRect,
    pub(super) layer_pixel_rect: [f32; 4],
    pub(super) size: (u32, u32),
    pub(super) scale: f32,
    pub(super) snap: Point,
    pub(super) rounded_mask: Option<RoundedCompositeMask>,
}

impl ShaderPlace {
    // This place with an earlier picture of `rect` in it, at the size it has.
    pub(super) fn of_earlier(mut self, rect: DeviceRect) -> Self {
        if let ShaderPlacement::Grid(dest) = &mut self.placement {
            *dest = moved_with(*dest, self.surface_rect, rect);
        }
        self.surface_rect = rect;
        self.size = rect.pixel_size();
        self
    }
}

// Where `rect` of a layer lands when `known` of it lands at `dest`.
pub(super) fn moved_with(dest: DeviceRect, known: DeviceRect, rect: DeviceRect) -> DeviceRect {
    DeviceRect {
        x: dest.x + rect.x - known.x,
        y: dest.y + rect.y - known.y,
        ..rect
    }
}

// The input of a layer its shader alone draws: nothing.
const NO_INPUT: u64 = 0;
