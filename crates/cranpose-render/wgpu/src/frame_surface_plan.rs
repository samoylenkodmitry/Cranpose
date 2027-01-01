// The surface a child renders into: all its content draws, or the part the
// page shows of it where the device does not hold the whole.

use cranpose_render_common::{
    graph::quad_bounds,
    raster_cache::{LayerRasterCacheKey, RasterScale},
};
use cranpose_ui_graphics::{Point, Rect, RenderEffect, expand_rect, whole};

use super::{
    ChildLayer, CompositeSource, DeviceRect, FrameExecutor, MAX_SURFACE_PIXELS, SurfaceRender,
    clipped, output_support, rendered_surface, renders_flat, union_rect,
};
use crate::{
    frame_graph::FrameCommandRecorder, pending_pipelines::RetainedPixels, scene::DrawOpKind,
    scenes::SceneView,
};

// The largest surface a layer renders into: the pixel budget, and the longest
// side of a texture on the device. A pool cuts a texture past that side, and
// its composite stretches what is left over the whole layer.
#[derive(Clone, Copy)]
pub(super) struct SurfaceBudget {
    side: u32,
}

impl SurfaceBudget {
    pub(super) fn holds(self, (width, height): (u32, u32)) -> bool {
        width <= self.side
            && height <= self.side
            && u64::from(width) * u64::from(height) <= MAX_SURFACE_PIXELS
    }

    // `scale`, or the largest scale below it at which `rect`'s snapped surface
    // fits the budget.
    fn fitted_scale(self, rect: Rect, scale: f32) -> f32 {
        let size = |scale: f32| {
            DeviceRect::from_logical(rect, scale)
                .snap_out()
                .pixel_size()
        };
        let (width, height) = size(scale);
        if self.holds((width, height)) {
            return scale;
        }
        let pixels = u64::from(width) * u64::from(height);
        let side = self.side as f32 / width.max(height) as f32;
        let area = (MAX_SURFACE_PIXELS as f32 / pixels as f32).sqrt();
        let mut fitted = scale * side.min(area).min(1.0);
        // Snapping out adds up to a pixel to each side.
        while !self.holds(size(fitted)) && fitted > 0.0 {
            fitted *= 0.995;
        }
        fitted
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "the budget by its type")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn surface_budget(&self) -> SurfaceBudget {
        SurfaceBudget {
            side: self.renderer.max_texture_dim(),
        }
    }
}

// A multiple of the side of every block of pixels that a blur reduces to one.
const PART_BLOCK: f32 = 16.0;

#[derive(Clone, Copy)]
pub(super) struct SurfacePlan {
    pub(super) surface_logical: Rect,
    // Whether the surface holds all of `surface_logical`.
    whole: bool,
    pub(super) surface_rect: DeviceRect,
    pub(super) grid_dest: Option<DeviceRect>,
    pub(super) grid_offset: Option<Point>,
    pub(super) device_phase: Point,
    pub(super) surface_scale: f32,
    pub(super) translated: bool,
    pub(super) width: u32,
    pub(super) height: u32,
    // Whether the child renders its content flat.
    pub(super) flat: bool,
    // Whether a backdrop in the child's content reads what lies beneath.
    pub(super) content_backdrop: bool,
}

impl SurfacePlan {
    // The surface of `child`, a child of `layer`: all that its content draws,
    // or the part of that worth rendering for what the page shows, `shown`,
    // where the whole is past the budget or reads its backdrop.
    pub(super) fn of(
        (layer, child): (SceneView<'_>, &ChildLayer),
        scale: f32,
        grid: Option<Point>,
        shown: DeviceRect,
        budget: SurfaceBudget,
    ) -> Option<Self> {
        let translated = (child.surface_scale - 1.0).abs() <= 1e-4;
        let surface_logical = child_surface_rect((layer, child), scale)?;
        let content_backdrop = layer.content(child).contains_backdrop();
        let surface_scale = scale * child.surface_scale;
        // A mesh samples its surface through its texture coordinates, and a
        // child off the pixel grid through its transform, at whatever scale it
        // rastered: past the budget, it rasters at the largest scale that
        // fits, softer, rather than not at all.
        let surface_scale = if grid.is_none() || !layer.mesh(child).is_empty() {
            budget.fitted_scale(surface_logical, surface_scale)
        } else {
            surface_scale
        };
        let child_rect = DeviceRect::from_logical(surface_logical, surface_scale).snap_out();
        let grid_offset = grid.map(|grid| {
            let offset = Point::new(grid.x * scale, grid.y * scale);
            if translated {
                Point::new(whole::round(offset.x), whole::round(offset.y))
            } else {
                offset
            }
        });
        let (surface_rect, whole, grid_dest, device_phase) = match grid_offset {
            Some(offset) => {
                let whole = child_rect.translated(offset).snap_out();
                let effect = layer.effect(child);
                let reach = || {
                    let reach = backdrop_reach(layer.content(child)) + effect_reach(effect);
                    whole::ceil(reach * surface_scale) + 1.0
                };
                let dest = if !budget.holds(whole.pixel_size()) {
                    whole_blocks(whole, rendered_surface(whole, shown, reach()))
                } else if content_backdrop && effect.is_none() {
                    rendered_surface(whole, shown, reach())
                } else {
                    whole
                };
                (
                    dest.translated(Point::new(-offset.x, -offset.y)),
                    dest == whole,
                    Some(dest),
                    Point::new(
                        offset.x - whole::floor(offset.x),
                        offset.y - whole::floor(offset.y),
                    ),
                )
            }
            None => (child_rect, true, None, Point::default()),
        };
        let (width, height) = surface_rect.pixel_size();
        if !budget.holds((width, height)) {
            log::error!(
                "[layer] dropping a layer whole: the {width}x{height} of it to render is past \
                 {MAX_SURFACE_PIXELS} pixels or a side of {}. Nothing it draws reaches the frame.",
                budget.side,
            );
            return None;
        }
        Some(Self {
            surface_logical,
            whole,
            surface_rect,
            grid_dest,
            grid_offset,
            device_phase,
            surface_scale,
            translated,
            width,
            height,
            content_backdrop,
            flat: renders_flat(layer, child),
        })
    }

    // The part of the child the surface holds: a kept surface of one part
    // never stands for another.
    fn rendered_logical(&self) -> Rect {
        if self.whole {
            return self.surface_logical;
        }
        let part = self.surface_rect;
        Rect {
            x: part.x / self.surface_scale,
            y: part.y / self.surface_scale,
            width: part.width / self.surface_scale,
            height: part.height / self.surface_scale,
        }
    }

    pub(super) fn cache_key(&self, child: &ChildLayer) -> Option<LayerRasterCacheKey> {
        (!self.content_backdrop && child.cache_policy.keeps_pixels()).then(|| {
            LayerRasterCacheKey::source_content(
                child.node_id,
                child.content_hash,
                self.rendered_logical(),
                (self.width, self.height),
                RasterScale::from_scale(self.surface_scale),
                self.device_phase,
            )
        })
    }

    pub(super) fn surface(
        &self,
        source: CompositeSource,
        region: Option<DeviceRect>,
        pixels: RetainedPixels,
    ) -> SurfaceRender {
        SurfaceRender {
            source,
            rect: self.surface_rect,
            scale: self.surface_scale,
            grid_dest: self.grid_dest,
            region,
            pixels,
            flat: self.flat,
        }
    }
}

// The part of `whole` made of all its blocks that `part` touches. A blur
// reduces its source in blocks that start at the edge of its surface, so a
// part on them blurs alike wherever the layer scrolls. A kept surface of the
// part also serves until the layer scrolls to its next block.
fn whole_blocks(whole: DeviceRect, part: DeviceRect) -> DeviceRect {
    let span = |start: f32, length: f32, from: f32, past: f32| {
        let first = ((from - start) / PART_BLOCK).floor() * PART_BLOCK;
        let last = ((past - start) / PART_BLOCK).ceil() * PART_BLOCK;
        (start + first, last.min(length) - first)
    };
    let (x, width) = span(whole.x, whole.width, part.x, part.x + part.width);
    let (y, height) = span(whole.y, whole.height, part.y, part.y + part.height);
    DeviceRect {
        x,
        y,
        width,
        height,
    }
}

// How far past a pixel of its output `effect` reads and writes.
fn effect_reach(effect: Option<&RenderEffect>) -> f32 {
    effect.map_or(0.0, |effect| {
        effect.input_padding() + effect.output_padding()
    })
}

pub(super) fn backdrop_reach(layer: SceneView<'_>) -> f32 {
    let own = layer
        .backdrop_layers()
        .iter()
        .map(|backdrop| effect_reach(Some(&backdrop.effect)));
    let children = layer.children().iter().map(|child| {
        effect_reach(layer.backdrop(child))
            .max(child.surface_scale * backdrop_reach(layer.content(child)))
    });
    own.chain(children).fold(0.0, f32::max)
}

/// The logical rect a child's surface covers: everything its content draws,
/// clipped to its bounds when it clips, expanded for its effect's reach.
pub(super) fn child_surface_rect(
    (layer, child): (SceneView<'_>, &ChildLayer),
    scale: f32,
) -> Option<Rect> {
    let surface_scale = scale * child.surface_scale;
    let bounds = if child.corner_radii.is_some() {
        Some(child.local_bounds)
    } else {
        union_rect(
            Some(child.local_bounds),
            scene_bounds(layer.content(child), surface_scale),
        )
    }?;
    let padding = effect_reach(layer.effect(child));
    let rect = expand_rect(bounds, padding);
    let rect = surface_within_budget(
        rect,
        expand_rect(child.local_bounds, padding),
        surface_scale,
    );
    (rect.width > 0.0 && rect.height > 0.0).then_some(rect)
}

// What a backdrop effect over `rect` writes: the shadow that glass casts falls
// outside of it.
fn backdrop_output(rect: Rect, effect: &RenderEffect) -> Rect {
    let written = expand_rect(rect, effect.output_padding());
    output_support(effect)
        .and_then(|support| support.translate(rect.x, rect.y).intersect(written))
        .unwrap_or(written)
}

pub(super) fn scene_bounds(layer: SceneView<'_>, scale: f32) -> Option<Rect> {
    let mut bounds = None;
    for op in layer.draw_ops() {
        let rect = match op.kind() {
            DrawOpKind::Run(index) => {
                let run = layer.run(index);
                clipped(run.bounds, run.placement.clip())
            }
            DrawOpKind::SolidFill(index) => {
                let fill = layer.solid_fill(index);
                clipped(fill.bounds(), fill.placement.clip())
            }
            DrawOpKind::Image(index) => {
                let image = layer.image(index);
                clipped(quad_bounds(image.quad), image.clip)
            }
            DrawOpKind::Text(index) => {
                let text = layer.text(index);
                clipped(text.rect, text.clip())
            }
            DrawOpKind::RRectShadow(index) => {
                crate::rrect_shadow::rrect_shadow_bounds(layer.rrect_shadow(index), scale)
            }
            DrawOpKind::RetainedChunk(index) => Some(layer.retained_chunk(index).bounds),
            DrawOpKind::Shadow(index) => {
                let shadow = layer.shadow_draw(index);
                let mut shadow_bounds = None;
                if let Some(run) = &shadow.shapes {
                    shadow_bounds = union_rect(shadow_bounds, Some(run.bounds));
                }
                for text in &shadow.texts {
                    shadow_bounds = union_rect(shadow_bounds, Some(text.rect));
                }
                shadow_bounds.and_then(|rect| {
                    let m = cranpose_render_common::geometry::blur_reach(shadow.blur_radius, scale);
                    let grown = Rect {
                        x: rect.x - m,
                        y: rect.y - m,
                        width: rect.width + m * 2.0,
                        height: rect.height + m * 2.0,
                    };
                    clipped(grown, shadow.clip)
                })
            }
        };
        bounds = union_rect(bounds, rect);
    }
    for effect in layer.effect_layers() {
        bounds = union_rect(bounds, clipped(effect.rect, effect.clip));
    }
    for backdrop in layer.backdrop_layers() {
        let written = backdrop_output(backdrop.rect, &backdrop.effect);
        bounds = union_rect(bounds, clipped(written, backdrop.clip));
    }
    for child in layer.children() {
        let surface_rect = child_surface_rect((layer, child), scale).unwrap_or(child.local_bounds);
        let written = layer
            .backdrop(child)
            .map(|effect| backdrop_output(child.local_bounds, effect));
        let surface_rect = union_rect(Some(surface_rect), written).unwrap_or(surface_rect);
        let child_bounds = child.transform.bounds_for_rect(surface_rect);
        bounds = union_rect(bounds, clipped(child_bounds, child.clip));
    }
    bounds
}

pub(super) fn surface_pixels(rect: Rect, scale: f32) -> u64 {
    let width = whole::ceil(rect.width * scale).max(0.0) as u64;
    let height = whole::ceil(rect.height * scale).max(0.0) as u64;
    width.saturating_mul(height)
}

/// Keeps a child's surface inside the pixel budget by falling back to the
/// child's own box.
///
/// The rect above covers everything the content draws, and a scroll or a wide
/// row reaches far past what the parent shows: one LeetCodeDaily draft made a
/// 1412x1480 layer ask for 5403x3315, which is 17.9M pixels against a 16.7M
/// budget. Over the budget the caller has no texture to render into and drops
/// the layer whole, so 555 draw ops of application UI became a blank window
/// with no error anywhere.
///
/// The child's own box is what the parent positions and clips, so anything
/// outside it was already clipped away or off the frame. Trading the overflow
/// for the visible pixels is the only answer that draws something.
pub(super) fn surface_within_budget(content: Rect, own_box: Rect, scale: f32) -> Rect {
    if surface_pixels(content, scale) <= MAX_SURFACE_PIXELS {
        return content;
    }
    if surface_pixels(own_box, scale) < surface_pixels(content, scale) {
        return own_box;
    }
    content
}
