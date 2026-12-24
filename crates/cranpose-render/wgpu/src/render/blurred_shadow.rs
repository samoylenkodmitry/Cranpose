// How a frame draws a shadow that needs a surface: it blurs the shadow's
// casters into a texture, or takes the texture an earlier frame kept, and
// queues its composite.

use std::rc::Rc;

use cranpose_render_common::geometry::blur_reach;
use cranpose_ui_graphics::{BlendMode, Rect, TileMode};

use super::{
    GpuRenderer, RunTier, SegmentClip, ShapePipelineKey, ShapeTurns, ViewportSnap,
    anchored_rect_to_device, expand_rect, intersect_device_rects,
    shadow_cache::{
        device_pixel_bounds, shadow_composite_mask, shadow_draw_bounds, shadow_scene,
        shadow_surface_cache_key, skip_shadow_draws,
    },
};
use crate::{
    draw_pass::{
        PassSegment, PassTarget, ResolvedComposite, ResolvedCompositeKind, SegmentLayout,
        SourceContent,
    },
    effect_renderer::{BlurDest, BlurSpec, CompositeSampleMode},
    frame::{DeviceRect, FrameRecording, Window},
    frame_graph::{FrameCommandRecorder, FrameTextureDescriptor},
    geometry::{DevicePixelBounds, translation_stable_anchored_device_pixel_bounds},
    offscreen::OffscreenTarget,
    pending_pipelines::PendingPipeline,
    scene::{RunDraw, ShadowDraw, TextDraw},
};

// A shadow's surface reaches past its casters and past the pixels that a frame
// draws of it by the reach of its blur. So no drawn pixel depends on what lies
// beyond the surface, and a shadow blurs with the programs of a glass.
const SURFACE_EDGE: TileMode = TileMode::Clamp;

fn shadow_anchor(shadow: &ShadowDraw) -> Option<crate::scene::SnapAnchor> {
    shadow
        .shapes
        .as_ref()
        .and_then(|run| run.placement.snap_anchor())
}

fn shadow_coverage_for_surface(
    shadow: &ShadowDraw,
    source_device: DevicePixelBounds,
    anchor: Option<crate::scene::SnapAnchor>,
    root_scale: f32,
    window: &Window,
) -> Option<(f32, f32, f32, f32)> {
    let mut coverage = window
        .cut(DeviceRect {
            x: source_device.x,
            y: source_device.y,
            width: source_device.width as f32,
            height: source_device.height as f32,
        })
        .map(|cut| (cut.x, cut.y, cut.width, cut.height));
    if let Some(clip) = shadow.clip {
        coverage = coverage.and_then(|coverage| {
            intersect_device_rects(coverage, anchored_rect_to_device(clip, anchor, root_scale))
        });
    }
    coverage
}

pub(crate) fn shadow_coverage(
    shadow: &ShadowDraw,
    root_scale: f32,
    window: &Window,
    max_texture_dim: u32,
) -> Option<DeviceRect> {
    if !shadow.requires_surface()
        || skip_shadow_draws()
        || !root_scale.is_finite()
        || root_scale <= 0.0
    {
        return None;
    }
    let surface = shadow_surface_bounds(shadow, root_scale, window, max_texture_dim)?;
    let (x, y, width, height) = shadow_coverage_for_surface(
        shadow,
        surface.bounds(),
        shadow_anchor(shadow),
        root_scale,
        window,
    )?;
    Some(DeviceRect {
        x,
        y,
        width,
        height,
    })
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "blurred shadows in their file"
)]
impl GpuRenderer {
    /// Resolves a blurred shadow at `z` into a texture and queues its
    /// composites. The shadow's shapes and texts render into a source the
    /// size of their blur footprint, blur in place and take the post-blur
    /// cutouts; the source is then blitted over the rect the shadow covers.
    /// A surface over the whole footprint lives in the shadow cache, keyed
    /// by its content and device placement, so a still label or a card
    /// scrolled by whole pixels re-blits its cached blur.
    /// The blurred shadow texture and whether the cache held it; a cut
    /// surface renders every frame.
    fn blurred_shadow_source<C: FrameCommandRecorder>(
        &mut self,
        frame: &mut FrameRecording<'_, C>,
        shadow: &ShadowDraw,
        surface: SurfaceBounds,
        pixel_radius: f32,
        root_scale: f32,
    ) -> Option<(Rc<OffscreenTarget>, bool, SourceContent)> {
        let source_device = surface.bounds();
        let key = matches!(surface, SurfaceBounds::Whole(_))
            .then(|| shadow_surface_cache_key(shadow, source_device, pixel_radius, root_scale));
        let owner = shadow.owner;
        let content = key.map_or(SourceContent::Transient, |key| {
            SourceContent::retained(&key)
        });
        if let Some((target, pixels)) = key.and_then(|key| self.cached_shadow(&key, owner)) {
            if pixels.is_interim() {
                let area = u64::from(target.width) * u64::from(target.height);
                self.pipelines
                    .note_interim_read(&self.frame_stats, pixels.deps(), area);
            }
            return Some((target, true, content));
        }
        // A shadow is left out until its blur lands, and until the shape that
        // cuts its hole can draw: without the hole it would darken what the
        // hole shows.
        let mut missing = smallvec::SmallVec::<[PendingPipeline; 2]>::new();
        let blurs = self.effect_renderer.blur_draws_now(
            &self.device,
            SURFACE_EDGE,
            (source_device.width, source_device.height),
            (pixel_radius, pixel_radius),
            &mut |pending| missing.push(pending),
        );
        if !blurs {
            self.await_shadow_blits(
                shadow,
                (source_device.width, source_device.height),
                (pixel_radius, root_scale),
                &mut |pending| missing.push(pending),
            );
        }
        let offset = [source_device.x, source_device.y];
        let holes =
            self.shadow_holes_draw_now(shadow, offset, &mut |pending| missing.push(pending));
        if !(blurs && holes) {
            self.pipelines
                .note_placeholder_deps(&self.frame_stats, &missing);
            return None;
        }
        let shape_only = shadow.texts.is_empty();
        if !shape_only {
            self.frame_stats.record_shadow_text_blur_fallback();
        }
        let mark = self.stand_in_mark();
        let source = self.render_shadow_source(
            frame,
            shadow,
            source_device,
            pixel_radius,
            root_scale,
            key.is_some(),
        )?;
        let pixels = self.retained_pixels_since(mark);
        let Some(key) = key else {
            return Some((source, false, content));
        };
        if shape_only {
            self.frame_stats
                .record_shadow_shape_cache_miss(source_device.width, source_device.height);
            self.frame_stats.maybe_print_shadow_shape_cache_miss(
                source_device,
                key.content_hash,
                pixel_radius,
                shadow.shapes.as_ref().map_or(0, RunDraw::record_count) as usize,
                shadow.clip,
            );
        }
        self.frame_txn
            .stage_shadow_insert(key, Rc::clone(&source), owner, pixels);
        Some((source, false, content))
    }

    // Awaits the blits that `resolve_blurred_shadow` and `blur_shadow_surface`
    // draw a left-out shadow's blur with: a bilinear one from its scratch size,
    // and one of whole texels for a result of the surface's `size`.
    #[inline(never)]
    fn await_shadow_blits(
        &self,
        shadow: &ShadowDraw,
        size: (u32, u32),
        (pixel_radius, root_scale): (f32, f32),
        missing: &mut impl FnMut(PendingPipeline),
    ) {
        let mask = shadow_composite_mask(shadow, shadow_anchor(shadow), root_scale);
        let scratch =
            crate::effect_renderer::blur_scratch_size(pixel_radius, pixel_radius, size.0, size.1);
        if scratch != size {
            let mode = CompositeSampleMode::Linear;
            self.effect_renderer
                .await_result_blit(&self.device, mode, mask, missing);
        }
        if scratch == size || shadow.post_blur_cutouts.is_some() {
            let mode = CompositeSampleMode::Nearest;
            self.effect_renderer
                .await_result_blit(&self.device, mode, mask, missing);
        }
    }

    // Whether the shapes that cut a hole in `shadow` draw now. Asks for the
    // pipelines of those that do not and hands them to `missing`.
    #[inline(never)]
    fn shadow_holes_draw_now(
        &mut self,
        shadow: &ShadowDraw,
        offset: [f32; 2],
        missing: &mut impl FnMut(PendingPipeline),
    ) -> bool {
        let mut draw_now = true;
        for run in shadow.shapes.iter().chain(&shadow.post_blur_cutouts) {
            let clip = SegmentClip::of(&run.placement, run.placement.clip().is_some());
            for segment in run.segment_records() {
                if segment.blend != BlendMode::DstOut {
                    continue;
                }
                let depth = self.run_pass_depth(run);
                let key = ShapePipelineKey::of_run(
                    segment,
                    &run.placement,
                    RunTier::Arena,
                    self.ablation.shape,
                    ShapeTurns::None,
                    (depth, clip),
                    ViewportSnap::of(offset),
                );
                if let Some(pending) = self.ready_run_draw(key, depth) {
                    missing(pending);
                    draw_now = false;
                }
            }
        }
        draw_now
    }

    #[inline(never)]
    pub(crate) fn resolve_blurred_shadow<C: FrameCommandRecorder>(
        &mut self,
        frame: &mut FrameRecording<'_, C>,
        shadow: &ShadowDraw,
        z: usize,
        root_scale: f32,
        window: &Window,
        resolved: &mut Vec<ResolvedComposite>,
    ) {
        if !shadow.requires_surface()
            || skip_shadow_draws()
            || !root_scale.is_finite()
            || root_scale <= 0.0
        {
            return;
        }
        let Some(surface) =
            shadow_surface_bounds(shadow, root_scale, window, self.max_texture_dim())
        else {
            return;
        };
        let source_device = surface.bounds();
        let anchor = shadow_anchor(shadow);
        let pixel_radius = shadow.blur_radius * root_scale;
        let Some((source, hit, content)) =
            self.blurred_shadow_source(frame, shadow, surface, pixel_radius, root_scale)
        else {
            return;
        };
        let dest = (
            source_device.x,
            source_device.y,
            source_device.width as f32,
            source_device.height as f32,
        );
        let Some(coverage) =
            shadow_coverage_for_surface(shadow, source_device, anchor, root_scale, window)
        else {
            return;
        };
        if hit && shadow.texts.is_empty() {
            self.frame_stats.record_shadow_shape_cache_hit(
                (coverage.2 as u64).saturating_mul(coverage.3 as u64),
            );
        }
        let rounded_mask = shadow_composite_mask(shadow, anchor, root_scale);
        let downscaled =
            (source.width, source.height) != (source_device.width, source_device.height);
        let (sample_mode, source_viewport) = if downscaled {
            (
                CompositeSampleMode::Linear,
                Some((0.0, 0.0, source.width as f32, source.height as f32)),
            )
        } else {
            (CompositeSampleMode::Nearest, None)
        };
        resolved.push(ResolvedComposite {
            z_index: z,
            source,
            content,
            dest,
            scissor: Some(coverage),
            kind: ResolvedCompositeKind::Blit {
                alpha: 1.0,
                blend_mode: BlendMode::SrcOver,
                rounded_mask,
                sample_mode,
                source_viewport,
            },
        });
    }

    /// Draws a shadow's shapes and texts into a surface covering `bounds`
    /// and blurs it. A wide blur runs at its scratch size and its result
    /// stays there, read bilinearly by the composite; a post-blur cutout
    /// needs the surface's full size, so the blurred result is interpolated
    /// back into it first and the cutout drawn at that size. A retained
    /// result feeds the shadow cache; a transient one is registered with
    /// the frame's transients and released with them. `None` when the
    /// shadow draws nothing.
    fn render_shadow_source<C: FrameCommandRecorder>(
        &mut self,
        frame: &mut FrameRecording<'_, C>,
        shadow: &ShadowDraw,
        bounds: DevicePixelBounds,
        pixel_radius: f32,
        root_scale: f32,
        retained: bool,
    ) -> Option<Rc<OffscreenTarget>> {
        let (width, height) = (bounds.width, bounds.height);
        let (scratch_width, scratch_height) =
            crate::effect_renderer::blur_scratch_size(pixel_radius, pixel_radius, width, height);
        let full_size_result = shadow.post_blur_cutouts.is_some()
            || (scratch_width, scratch_height) == (width, height);
        let (result_width, result_height) = if full_size_result {
            (width, height)
        } else {
            (scratch_width, scratch_height)
        };
        let result = if retained {
            self.acquire_shadow_surface(result_width, result_height)
        } else {
            self.shadow_transient(frame, "Shadow Result", result_width, result_height)
        };
        let source_transient = (!full_size_result).then(|| {
            self.acquire_pass_local_transient(frame.recorder, "Shadow Source", width, height)
        });
        let offset = [bounds.x, bounds.y];
        let drew = {
            let source_view = source_transient
                .as_ref()
                .map_or(&result.view, |(_, target)| &target.view);
            let target = PassTarget {
                view: source_view,
                width,
                height,
            };
            self.encode_shadow_scene(
                (frame.recorder, frame.pass_scratch),
                target,
                (
                    shadow.shapes.as_ref(),
                    &shadow.texts,
                    blur_reach(shadow.blur_radius, root_scale),
                ),
                (offset, root_scale),
                (
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    "Shadow Source Pass",
                ),
            )
        };
        let result = match drew {
            Ok(true) => {
                if pixel_radius > 0.0 {
                    let source_ref = source_transient
                        .as_ref()
                        .map_or_else(|| result.as_ref(), |(_, target)| target.as_ref());
                    self.blur_shadow_surface(frame, source_ref, &result, pixel_radius);
                }
                Some(result)
            }
            Ok(false) => {
                if retained {
                    self.shadow_surfaces.keep_spare(result);
                }
                None
            }
            Err(error) => {
                log::error!("shadow source pass failed: {error}");
                None
            }
        };
        if let Some((descriptor, target)) = source_transient {
            frame
                .recorder
                .release_transient_offscreen(descriptor, target);
        }
        let result = result?;
        let target = PassTarget {
            view: &result.view,
            width,
            height,
        };
        if let Some(cutout_run) = &shadow.post_blur_cutouts
            && let Err(error) = self.encode_shadow_scene(
                (frame.recorder, frame.pass_scratch),
                target,
                (Some(cutout_run), &[], 0.0),
                (offset, root_scale),
                (wgpu::LoadOp::Load, "Shadow Cutout Pass"),
            )
        {
            log::error!("shadow cutout pass failed: {error}");
        }
        Some(result)
    }

    // Draws `shapes` and `texts`, their clips grown by the margin, into
    // `target` at `offset`, through the scene the shadow surfaces keep,
    // which holds none of them after.
    fn encode_shadow_scene<C: FrameCommandRecorder>(
        &mut self,
        (recorder, scratch): (&mut C, &mut crate::draw_pass::PassScratch),
        target: PassTarget<'_>,
        (shapes, texts, input_margin): (Option<&RunDraw>, &[TextDraw], f32),
        (offset, root_scale): ([f32; 2], f32),
        (load_op, label): (wgpu::LoadOp<wgpu::Color>, &'static str),
    ) -> Result<bool, String> {
        let mut scenes = self.shadow_surfaces.scenes.take().unwrap_or_default();
        let layer = shadow_scene(&mut scenes, shapes, texts, input_margin);
        let segment = PassSegment::plain(scenes.view(layer), offset, root_scale);
        let drew = self.encode_pass(
            (recorder, scratch),
            target,
            (std::slice::from_ref(&segment), SegmentLayout::Stacked),
            load_op,
            label,
        );
        scenes.clear();
        self.shadow_surfaces.scenes = Some(scenes);
        drew
    }

    // Blurs `source` into `result`. A result the size of the source that
    // the blur's scratch is smaller than takes the blur interpolated back
    // up from the scratch size.
    fn blur_shadow_surface<C: FrameCommandRecorder>(
        &mut self,
        frame: &mut FrameRecording<'_, C>,
        source: &OffscreenTarget,
        result: &OffscreenTarget,
        pixel_radius: f32,
    ) {
        let (width, height) = (source.width, source.height);
        let (scratch_width, scratch_height) =
            crate::effect_renderer::blur_scratch_size(pixel_radius, pixel_radius, width, height);
        let (result_width, result_height) = (result.width, result.height);
        let full_size_result = (result_width, result_height) == (width, height);
        let (scratch_descriptor, scratch) = self.acquire_pass_local_transient(
            frame.recorder,
            "Shadow Blur Scratch",
            scratch_width,
            scratch_height,
        );
        let blurred = (full_size_result && (scratch_width, scratch_height) != (width, height))
            .then(|| {
                self.acquire_pass_local_transient(
                    frame.recorder,
                    "Shadow Blur Result",
                    scratch_width,
                    scratch_height,
                )
            });
        let (view, size) = match &blurred {
            Some((_, blurred)) => (&blurred.view, (scratch_width, scratch_height)),
            None => (&result.view, (result_width, result_height)),
        };
        let passes = self.effect_renderer.encode_blur_scissored_ping_pong_passes(
            frame.recorder,
            &self.device,
            source,
            &scratch,
            BlurDest {
                view,
                size,
                scissor: None,
            },
            BlurSpec::uniform(pixel_radius, SURFACE_EDGE),
        );
        frame.recorder.record_passes(passes);
        self.effect_renderer.record_blur_pass();
        frame
            .recorder
            .release_transient_offscreen(scratch_descriptor, scratch);
        if let Some((descriptor, blurred)) = blurred {
            self.effect_renderer.encode_upscale_pass(
                frame.recorder,
                &self.device,
                &blurred,
                &result.view,
            );
            frame.recorder.record_pass();
            frame
                .recorder
                .release_transient_offscreen(descriptor, blurred);
        }
    }

    // A retained shadow surface: the spare of its size that an owner drew
    // over, blurred into where it lies, or else a target of the pool. The
    // frame acquires it either way.
    fn acquire_shadow_surface(&mut self, width: u32, height: u32) -> Rc<OffscreenTarget> {
        let Some(spare) = self.shadow_surfaces.take_spare(width, height) else {
            return Rc::new(self.acquire_retained_surface(width, height));
        };
        self.frame_stats
            .record_offscreen_acquire(width, height, spare.format(), false);
        spare
    }

    /// A transient surface of a shadow's frame, released with the frame's
    /// transients.
    fn acquire_pass_local_transient<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        label: &'static str,
        width: u32,
        height: u32,
    ) -> (FrameTextureDescriptor, Rc<OffscreenTarget>) {
        let descriptor = self.transient_offscreen_descriptor(label, width, height);
        let target = recorder.acquire_transient_offscreen(&self.device, descriptor);
        (descriptor, target)
    }

    fn shadow_transient<C: FrameCommandRecorder>(
        &self,
        frame: &mut FrameRecording<'_, C>,
        label: &'static str,
        width: u32,
        height: u32,
    ) -> Rc<OffscreenTarget> {
        let (descriptor, target) =
            self.acquire_pass_local_transient(frame.recorder, label, width, height);
        frame.transients.push((descriptor, Rc::clone(&target)));
        target
    }
}

// The device pixels a shadow's surface covers.
#[derive(Clone, Copy)]
enum SurfaceBounds {
    // The shadow's whole footprint, which frames keep: it stays the same
    // while the shadow draws the same casters in the same place, whatever
    // part of the page a frame draws.
    Whole(DevicePixelBounds),
    // The part near what the frame draws of a footprint no texture holds,
    // drawn for this frame alone.
    Cut(DevicePixelBounds),
}

impl SurfaceBounds {
    fn bounds(self) -> DevicePixelBounds {
        match self {
            Self::Whole(bounds) | Self::Cut(bounds) => bounds,
        }
    }
}

// The surface of `shadow`: its whole footprint within its clip when a
// texture holds it, a shape-only one placed so that a translation by whole
// pixels keeps it, and otherwise the part of the footprint near what the
// frame draws. `None` when the frame draws none of it.
fn shadow_surface_bounds(
    shadow: &ShadowDraw,
    root_scale: f32,
    window: &Window,
    max_texture_dim: u32,
) -> Option<SurfaceBounds> {
    let margin = blur_reach(shadow.blur_radius, root_scale);
    let footprint = expand_rect(shadow_draw_bounds(shadow)?, margin, margin);
    let visible = match shadow.clip {
        Some(clip) => footprint.intersect(expand_rect(clip, margin, margin))?,
        None => footprint,
    };
    let drawn = window.cut_near(
        DeviceRect::from_logical(visible, root_scale),
        margin * root_scale,
    )?;
    let whole = if shadow.texts.is_empty() {
        let anchor = shadow_anchor(shadow);
        translation_stable_anchored_device_pixel_bounds(
            footprint,
            anchor,
            root_scale,
            max_texture_dim,
        )
    } else {
        device_pixel_bounds(visible, root_scale, max_texture_dim)
    };
    if let Some(whole) = whole {
        return Some(SurfaceBounds::Whole(whole));
    }
    let drawn = Rect {
        x: drawn.x / root_scale,
        y: drawn.y / root_scale,
        width: drawn.width / root_scale,
        height: drawn.height / root_scale,
    };
    device_pixel_bounds(drawn, root_scale, max_texture_dim).map(SurfaceBounds::Cut)
}
