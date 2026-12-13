// Layers a runtime shader draws over their content in the pass beneath,
// and layers drawn by their shader alone.

use std::rc::Rc;

use cranpose_render_common::{
    graph::{CachePolicy, ProjectiveTransform},
    raster_cache::{LayerRasterCacheKey, RasterScale},
};
use cranpose_ui_graphics::{BlendMode, Point, Rect, RenderEffect, RenderHash, RuntimeShader};

use super::{
    ChildFrame, ChildLayer, CompositeSlot, CompositeSource, DeviceRect, FrameExecutor,
    MAX_SURFACE_PIXELS, ResolvedComposite, SourceContent, SurfaceRender, TRANSPARENT_SOURCE,
    child_composite_support, child_surface_rect, draws_nothing, expand_rect, grid_rounded_mask,
    layer_pixel_rect, placeholder_mask, projected_child_composite,
};
use crate::{
    effect_renderer::{EffectReads, RoundedCompositeMask},
    frame_graph::FrameCommandRecorder,
    kept_pixels::disk_key,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
    render::transparent_sources::TransparentInput,
    scenes::SceneView,
};

#[expect(clippy::multiple_inherent_impl, reason = "shader layers in their file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // Whether a child's runtime shader can draw in the final pass over the
    // child's content: the shader must apply the child's clip and alpha
    // itself unless the child has neither.
    pub(super) fn shader_tail_composites(
        &mut self,
        child: &ChildLayer,
        shader: &RuntimeShader,
    ) -> bool {
        let plain = child.alpha >= 1.0 && child.rounded_clip.is_none();
        shader.substrates().is_empty()
            && child.blend_mode == BlendMode::SrcOver
            && (plain || shader.batched_source())
            && self
                .renderer
                .effect_renderer
                .shader_cache
                .position_independent(shader)
    }

    /// The child's shader drawn in the final pass over its surface: `None`
    /// when it does not draw that way, no composite while its pipeline
    /// compiles.
    pub(super) fn shader_tail_over_surface(
        &mut self,
        child: &ChildLayer,
        surface: &SurfaceRender,
        snap: Point,
        z: usize,
        scale: f32,
        visible: DeviceRect,
    ) -> Option<Option<ResolvedComposite>> {
        let effect = child.effect.as_ref()?;
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        let dest = surface.grid_dest?;
        let visible = dest.intersect(visible)?;
        if !self.shader_tail_composites(child, shader) {
            return None;
        }
        if surface.region.is_some() && !shader.batched_source() {
            return None;
        }
        let layer_pixel_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        let source_size = surface.pixel_size();
        if !self.effect_draws_now(effect, layer_pixel_rect, source_size) {
            return Some(None);
        }
        let slot = CompositeSlot {
            z,
            source: surface.source.clone(),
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
        let effect = child.effect.as_ref()?;
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        if !draws_nothing(layer.content(child)) || !self.shader_tail_composites(child, shader) {
            return None;
        }
        let place = shader_only_place((layer, child), effect, shader, z, scale, frame, visible)?;
        let (layer_pixel_rect, rounded_mask) = (place.layer_pixel_rect, place.rounded_mask);
        if child.cache_policy == CachePolicy::Offscreen
            && let Some(kept) = self.kept_shader_output(child, effect, shader, &place)
        {
            return Some(kept);
        }
        if !self.shader_draws_or_paces(effect, shader, layer_pixel_rect, place.size, 1) {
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
        layer_pixel_rect: [f32; 4],
        source_size: (u32, u32),
        budget_pixels: u64,
    ) -> bool {
        let layer_pixels = crate::effect_renderer::layer_pixels(layer_pixel_rect);
        let specialization = shader.draw_specialization(layer_pixels);
        if self
            .renderer
            .effect_renderer
            .shader_cache
            .is_ready_without_queueing(shader, specialization)
        {
            return true;
        }
        let already_queued = self
            .renderer
            .effect_renderer
            .shader_cache
            .is_queued(shader, specialization);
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
        if !self.effect_draws_now(effect, layer_pixel_rect, source_size) {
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
            self.renderer
                .frame_stats
                .record_layer_cache_hit(&key, width, height);
            return Some(composite_kept_shader(
                child,
                place,
                key,
                cached.texture,
                cached.region,
            ));
        }
        if !self.renderer.layer_cache.fits(width, height) {
            return None;
        }
        // an earlier launch's pixels upload in place of a fill, without
        // compiling the shader that drew them
        let stored_key = disk_key(&key);
        let pixels = u64::from(width) * u64::from(height);
        let format = self.renderer.pipelines.composition_format;
        let stored = self
            .renderer
            .layer_cache
            .disk
            .holds(stored_key, place.size, format);
        if stored {
            let kept = Rc::new(self.renderer.acquire_retained_surface(width, height));
            let uploaded =
                self.renderer
                    .layer_cache
                    .disk
                    .upload(&self.renderer.queue, stored_key, &kept);
            if let Some(stats) = uploaded {
                crate::render::frame_history::DIAG_UPLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.renderer.layer_cache.fills.note_disk_upload();
                self.renderer
                    .frame_stats
                    .record_layer_cache_miss(&key, width, height);
                self.renderer.frame_stats.record_command_stats(stats);
                let retained = Retained::surface(Rc::clone(&kept), RetainedPixels::Final);
                self.renderer.stage_layer_insert(key, retained, None);
                return Some(composite_kept_shader(child, place, key, kept, None));
            }
        }
        if let Some(deferral) = self.renderer.layer_cache.fills.deferral(pixels) {
            crate::render::frame_history::DIAG_DEFERRALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let stats = &self.renderer.frame_stats;
            self.renderer.pipelines.note_deferred_fill(stats, deferral);
            return Some(self.shader_placeholder(child, shader, place));
        }
        if !self.shader_draws_or_paces(effect, shader, place.layer_pixel_rect, place.size, pixels) {
            crate::render::frame_history::DIAG_PLACEHOLDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Some(self.shader_placeholder(child, shader, place));
        }
        crate::render::frame_history::DIAG_FILLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.renderer
            .frame_stats
            .record_layer_cache_miss(&key, width, height);
        let kept = Rc::new(self.renderer.acquire_retained_surface(width, height));
        let input = self.transparent_input(shader);
        let source = (self.renderer).transparent_source(self.recorder, (width, height), input);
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
    z: usize,
    scale: f32,
    frame: &ChildFrame,
    visible: DeviceRect,
) -> Option<ShaderPlace> {
    let downscaled_offscreen = frame.translation.is_none() && can_project_kept_shader(child);
    if frame.translation.is_none() && !downscaled_offscreen {
        return None;
    }
    let support =
        child_composite_support(child, shader.output_support(), frame.snap, scale, visible)?;
    let surface_logical = if downscaled_offscreen {
        let padding = effect.input_padding() + effect.output_padding();
        let rect = expand_rect(child.local_bounds, padding);
        (rect.width > 0.0 && rect.height > 0.0).then_some(rect)?
    } else {
        child_surface_rect((layer, child), scale)?
    };
    let surface_rect = DeviceRect::from_logical(surface_logical, scale).snap_out();
    let (width, height) = surface_rect.pixel_size();
    if u64::from(width) * u64::from(height) > MAX_SURFACE_PIXELS {
        return None;
    }
    let mut pixel_rect = layer_pixel_rect(child, surface_rect, scale);
    let placement = match frame.translation {
        Some(translation) => {
            let exact_x = surface_rect.x + translation.x * scale;
            let exact_y = surface_rect.y + translation.y * scale;
            let dest_x = exact_x.round();
            let dest_y = exact_y.round();
            if child.cache_policy != CachePolicy::Offscreen {
                pixel_rect[0] += exact_x - dest_x;
                pixel_rect[1] += exact_y - dest_y;
            }
            ShaderPlacement::Grid(DeviceRect {
                x: dest_x,
                y: dest_y,
                width: surface_rect.width,
                height: surface_rect.height,
            })
        }
        None => ShaderPlacement::Projected { dest: frame.dest },
    };
    Some(ShaderPlace {
        z,
        surface_rect,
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
        && child.mesh.is_empty()
        && child.rounded_clip.is_none()
        && axis_aligned_downscale(child.transform)
}

pub(super) fn composite_kept_shader(
    child: &ChildLayer,
    place: &ShaderPlace,
    key: LayerRasterCacheKey,
    texture: Rc<OffscreenTarget>,
    region: Option<DeviceRect>,
) -> Option<ResolvedComposite> {
    let source = CompositeSource {
        texture,
        content: SourceContent::retained(&key),
    };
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
                scale: place.scale,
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
pub(super) struct ShaderPlace {
    pub(super) z: usize,
    pub(super) surface_rect: DeviceRect,
    pub(super) placement: ShaderPlacement,
    pub(super) visible: DeviceRect,
    pub(super) layer_pixel_rect: [f32; 4],
    pub(super) size: (u32, u32),
    pub(super) scale: f32,
    pub(super) snap: Point,
    pub(super) rounded_mask: Option<RoundedCompositeMask>,
}

// The input of a layer its shader alone draws: nothing.
const NO_INPUT: u64 = 0;
