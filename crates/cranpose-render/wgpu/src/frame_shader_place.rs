// The place of a layer that its shader alone draws, and its composition there.

use std::rc::Rc;

use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::Point;

use super::{
    ChildLayer, CompositeSlot, CompositeSource, DeviceRect, ResolvedComposite, SourceContent,
    SurfaceRender, projected_child_composite,
};
use crate::{
    effect_renderer::RoundedCompositeMask, offscreen::OffscreenTarget,
    pending_pipelines::RetainedPixels,
};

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
