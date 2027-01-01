// The output of an effect over a layer's surface: from the layer cache, drawn
// in this frame, or painted by the GPU in bands after it.

use std::{rc::Rc, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::{RenderEffect, RenderHash};

use super::{
    CompositeSource, DeviceRect, FrameExecutor, ResolvedComposite, SurfaceRender, layer_pixel_rect,
    shader_layers::surface_effect_cache_key,
    shader_place::{ShaderPlace, composite_shader_atlas_output},
};
use crate::{
    collect::ChildLayer,
    draw_pass::SourceContent,
    effect_renderer::EffectReads,
    frame_graph::FrameCommandRecorder,
    layer_cache::Retained,
    offscreen::OffscreenTarget,
    paintings::{Ask, Painted},
    pending_pipelines::RetainedPixels,
    render::admission_gate::{AdmissionGate, NodeGate},
    scenes::SceneView,
};

// What a frame shows of an effect's output.
pub(super) enum EffectOutput {
    Drawn(CompositeSource),
    // Nothing yet: the effect's pipelines compile, or the GPU still paints its
    // first picture.
    Waits,
    // The picture before the one that is due, and its place in the layer.
    Earlier(CompositeSource, DeviceRect),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the output of an effect in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    // The child's effect applied over its surface. Over a retained surface
    // the output is a pure function of the surface's content and the
    // effect, so it lives in the layer cache once the same output was
    // wanted two frames running: an animated effect over still content is
    // drawn afresh, and content that changes carries its effect with it. An
    // effect that takes the GPU long is kept from its first output on. Out of
    // line: most surfaces carry no effect.
    #[inline(never)]
    pub(super) fn effect_over_surface(
        &mut self,
        child: &ChildLayer,
        surface: &SurfaceRender,
        effect: &RenderEffect,
    ) -> Result<EffectOutput, String> {
        let layer_pixel_rect = layer_pixel_rect(child, surface.rect, surface.scale);
        let source = &surface.source.texture;
        let (width, height) = surface.pixel_size();
        if !self.effect_draws_now(effect, (width, height)) {
            return Ok(EffectOutput::Waits);
        }
        let content = surface.source.content.derived(&effect.render_hash());
        if let Some((node_id, key)) =
            surface_effect_cache_key(child, surface, effect, layer_pixel_rect)
        {
            if let Some(cached) = self.renderer.cached_layer(&key) {
                let texture = Rc::clone(&cached.texture);
                self.renderer
                    .frame_stats
                    .record_layer_cache_hit(&key, width, height);
                if let Some(gate) = self.renderer.gates.node(node_id, NodeGate::Effect) {
                    gate.hit(key);
                }
                return Ok(EffectOutput::Drawn(CompositeSource { texture, content }));
            }
            let fits = self.renderer.layer_cache.fits(width, height);
            let heavy = fits && self.effect_is_heavy(effect, (width, height));
            if heavy
                && let RenderEffect::Shader { shader } = effect
                && shader.substrates().is_empty()
                && surface.region.is_none()
            {
                let ask = Ask {
                    node: node_id,
                    key,
                    source: Rc::clone(source),
                    shader: Arc::clone(shader),
                    layer_pixel_rect,
                    rect: surface.rect,
                };
                if let Some(output) = self.painted(ask, &surface.pixels) {
                    return Ok(output);
                }
            }
            self.renderer
                .frame_stats
                .record_layer_cache_miss(&key, width, height);
            let admits = heavy
                || self.renderer.gates.observe_node(
                    (node_id, NodeGate::Effect),
                    key,
                    AdmissionGate::copied,
                    &mut self.renderer.frame_txn,
                );
            if admits && fits {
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
                let whole = pixels.is_final();
                let retained = Retained::surface(Rc::clone(&dest), pixels);
                let kept = self.renderer.stage_layer_insert(key, retained, None);
                if heavy && whole {
                    self.keep_whole_painting(node_id, key, surface.rect);
                } else if kept && !heavy {
                    self.renderer
                        .frame_txn
                        .stage_node_admission(node_id, NodeGate::Effect);
                }
                return Ok(EffectOutput::Drawn(CompositeSource {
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
        Ok(EffectOutput::Drawn(CompositeSource { texture, content }))
    }

    // Whether the GPU paints the effect of `child`, a child of `layer`, from
    // its surface of `size` pixels. Such a surface is kept for the painting
    // even where it changes each frame.
    #[cold]
    #[inline(never)]
    pub(super) fn paints_from(
        &mut self,
        (layer, child): (SceneView<'_>, &ChildLayer),
        size: (u32, u32),
    ) -> bool {
        let effect = layer.effect(child);
        effect.is_some_and(|effect| self.effect_is_heavy(effect, size))
            && self.renderer.layer_cache.fits(size.0, size.1)
    }

    // What this frame shows of the picture that `ask` names. The GPU paints it
    // after the frame, from a source that holds `pixels`. `None` where the frame
    // draws the effect whole: in a capture, which no later frame completes, and
    // where a frame of a page in motion has room for the draw.
    pub(super) fn painted(&mut self, ask: Ask, pixels: &RetainedPixels) -> Option<EffectOutput> {
        let renderer = &mut *self.renderer;
        if renderer.layer_cache.paintings.capturing {
            return None;
        }
        let before = renderer.layer_cache.paintings.painted(ask.node);
        if before.is_some_and(|before| before.key != ask.key) {
            let paintings = &mut renderer.layer_cache.paintings;
            let draws = &mut renderer.effect_renderer.shader_cache.heavy_draws;
            let (source, size) = (ask.shader.source_hash(), ask.rect.pixel_size());
            if let Some(time) = draws.whole_draw(source, size, paintings.drawn_whole) {
                paintings.drawn_whole += time;
                return None;
            }
        }
        // A source that itself waits for something brings a frame of its own.
        if pixels.is_final() {
            renderer.layer_cache.paintings.ask(ask);
            renderer.pipelines.note_painting(&renderer.frame_stats);
        }
        let earlier = before.and_then(|Painted { key, rect, .. }| {
            let texture = Rc::clone(&renderer.cached_layer(&key)?.texture);
            let content = SourceContent::retained(&key);
            Some(EffectOutput::Earlier(
                CompositeSource { texture, content },
                rect,
            ))
        });
        Some(earlier.unwrap_or(EffectOutput::Waits))
    }

    // What this frame shows of a layer that a heavy shader alone draws, as
    // `kept_shader_output` does, over the transparent `source`.
    #[cold]
    #[inline(never)]
    pub(super) fn painted_kept_shader(
        &mut self,
        (child, effect): (&ChildLayer, &RenderEffect),
        place: &ShaderPlace,
        key: LayerRasterCacheKey,
        source: &Rc<OffscreenTarget>,
    ) -> Option<Option<ResolvedComposite>> {
        let RenderEffect::Shader { shader } = effect else {
            return None;
        };
        let ask = Ask {
            node: child.node_id?,
            key,
            source: Rc::clone(source),
            shader: Arc::clone(shader),
            layer_pixel_rect: place.layer_pixel_rect,
            rect: place.surface_rect,
        };
        Some(match self.painted(ask, &RetainedPixels::Final)? {
            EffectOutput::Earlier(CompositeSource { texture, content }, rect) => {
                let place = place.of_earlier(rect);
                composite_shader_atlas_output(child, &place, content, texture, None)
            }
            _ => self.shader_placeholder(child, shader, place),
        })
    }

    // Keeps the picture of a heavy effect that this frame drew whole.
    pub(super) fn keep_whole_painting(
        &mut self,
        node: NodeId,
        key: LayerRasterCacheKey,
        rect: DeviceRect,
    ) {
        let painted = Painted { node, key, rect };
        if let Some(before) = self.renderer.layer_cache.paintings.keep(painted) {
            self.renderer.stage_layer_remove(before);
        }
    }
}
