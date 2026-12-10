// The surface a child renders into: all its content draws, within the
// pixel budget.

use cranpose_render_common::raster_cache::{LayerRasterCacheKey, RasterScale};
use cranpose_ui_graphics::{Point, Rect, RenderEffect, whole};

use super::{
    ChildLayer, CompositeSource, DeviceRect, MAX_SURFACE_PIXELS, SurfaceRender, expand_rect,
    rendered_surface, renders_flat, scene_bounds, union_rect,
};
use crate::{pending_pipelines::RetainedPixels, scenes::SceneView};

#[derive(Clone, Copy)]
pub(super) struct SurfacePlan {
    pub(super) surface_logical: Rect,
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
    // The surface of `child`, a child of `layer`.
    pub(super) fn of(
        (layer, child): (SceneView<'_>, &ChildLayer),
        scale: f32,
        grid: Option<Point>,
        shown: DeviceRect,
    ) -> Option<Self> {
        let translated = (child.surface_scale - 1.0).abs() <= 1e-4;
        let surface_logical = child_surface_rect((layer, child), scale)?;
        let content_backdrop = layer.content(child).contains_backdrop();
        let surface_scale = scale * child.surface_scale;
        // A mesh samples its surface through its texture coordinates, at
        // whatever scale it rastered: past the budget, it rasters at the
        // largest scale that fits, softer, rather than not at all.
        let surface_scale = match child.mesh.first() {
            Some(_) => scale_within_budget(surface_logical, surface_scale),
            None => surface_scale,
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
        let (surface_rect, grid_dest, device_phase) = match grid_offset {
            Some(offset) => {
                let whole = child_rect.translated(offset).snap_out();
                let dest = if content_backdrop && child.effect.is_none() {
                    let reach =
                        whole::ceil(backdrop_reach(layer.content(child)) * surface_scale) + 1.0;
                    rendered_surface(whole, shown, reach)
                } else {
                    whole
                };
                (
                    dest.translated(Point::new(-offset.x, -offset.y)),
                    Some(dest),
                    Point::new(
                        offset.x - whole::floor(offset.x),
                        offset.y - whole::floor(offset.y),
                    ),
                )
            }
            None => (child_rect, None, Point::default()),
        };
        let (width, height) = surface_rect.pixel_size();
        if u64::from(width) * u64::from(height) > MAX_SURFACE_PIXELS {
            log::error!(
                "[layer] dropping a layer whole: {width}x{height} is past the {MAX_SURFACE_PIXELS} pixel budget, \
                 and its own {:.0}x{:.0} box does not fit either. Nothing it draws reaches the frame.",
                child.local_bounds.width,
                child.local_bounds.height,
            );
            return None;
        }
        Some(Self {
            surface_logical,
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

    pub(super) fn cache_key(&self, child: &ChildLayer) -> Option<LayerRasterCacheKey> {
        (!self.content_backdrop && child.cache_policy.keeps_pixels()).then(|| {
            LayerRasterCacheKey::source_content(
                child.node_id,
                child.content_hash,
                self.surface_logical,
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

pub(super) fn backdrop_reach(layer: SceneView<'_>) -> f32 {
    let padding = |effect: &RenderEffect| effect.input_padding() + effect.output_padding();
    let own = layer
        .backdrop_layers()
        .iter()
        .map(|backdrop| padding(&backdrop.effect));
    let children = layer.children().iter().map(|child| {
        child
            .backdrop
            .as_ref()
            .map_or(0.0, padding)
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
    let bounds = if child.rounded_clip.is_some() {
        Some(child.local_bounds)
    } else {
        union_rect(
            Some(child.local_bounds),
            scene_bounds(layer.content(child), surface_scale),
        )
    }?;
    let padding = child.effect.as_ref().map_or(0.0, |effect| {
        effect.input_padding() + effect.output_padding()
    });
    let rect = expand_rect(bounds, padding);
    let rect = surface_within_budget(
        rect,
        expand_rect(child.local_bounds, padding),
        surface_scale,
    );
    (rect.width > 0.0 && rect.height > 0.0).then_some(rect)
}

pub(super) fn surface_pixels(rect: Rect, scale: f32) -> u64 {
    let width = whole::ceil(rect.width * scale).max(0.0) as u64;
    let height = whole::ceil(rect.height * scale).max(0.0) as u64;
    width * height
}

/// `scale`, or the largest scale below it at which `rect`'s snapped surface
/// fits the pixel budget.
pub(super) fn scale_within_budget(rect: Rect, scale: f32) -> f32 {
    let pixels = |scale: f32| {
        let (width, height) = DeviceRect::from_logical(rect, scale)
            .snap_out()
            .pixel_size();
        u64::from(width) * u64::from(height)
    };
    let needed = pixels(scale);
    if needed <= MAX_SURFACE_PIXELS {
        return scale;
    }
    let mut fitted = scale * (MAX_SURFACE_PIXELS as f32 / needed as f32).sqrt();
    // Snapping out adds up to a pixel to each side.
    while pixels(fitted) > MAX_SURFACE_PIXELS && fitted > 0.0 {
        fitted *= 0.995;
    }
    fitted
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
