//! Where a layer's own draws land in the device's pixels, and the paint that
//! falls on them.

use std::borrow::Cow;

use cranpose_render_common::{
    graph::ProjectiveTransform, layer_paint::LayerPaint, scene_store::LayerRef,
};
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect, TransformOrigin};

use super::RasterTraversalContext;

#[derive(Clone, Copy)]
pub(super) struct RasterLayerBounds {
    pub(super) device_origin: Point,
    pub(super) local_bounds: Rect,
}

impl RasterLayerBounds {
    pub(super) fn from_transformed_bounds(transformed_bounds: Rect, local_bounds: Rect) -> Self {
        Self {
            device_origin: Point::new(transformed_bounds.x, transformed_bounds.y),
            local_bounds,
        }
    }

    pub(super) fn raster_rect(self) -> Rect {
        Rect {
            x: self.device_origin.x,
            y: self.device_origin.y,
            width: self.local_bounds.width,
            height: self.local_bounds.height,
        }
    }
}

pub(super) struct RasterLayerMapping<'a> {
    pub(super) layer_bounds: RasterLayerBounds,
    pub(super) content_bounds: RasterLayerBounds,
    pub(super) transformed_bounds: Rect,
    pub(super) paint: Cow<'a, LayerPaint>,
    pub(super) scale_x: f32,
    pub(super) scale_y: f32,
}

const PLAIN_CONTENT_LAYER: GraphicsLayer = GraphicsLayer {
    transform_origin: TransformOrigin::new(0.0, 0.0),
    ..GraphicsLayer::DEFAULT
};

impl RasterLayerMapping<'_> {
    pub(super) fn draws_plain(&self) -> bool {
        !self.paint.paints() && self.scale_x == 1.0 && self.scale_y == 1.0
    }

    // The layer a node's draws take under this mapping: the plain one when
    // they draw as they were recorded.
    pub(super) fn content_layer(&self) -> Cow<'static, GraphicsLayer> {
        if self.draws_plain() {
            return Cow::Borrowed(&PLAIN_CONTENT_LAYER);
        }
        Cow::Owned(GraphicsLayer {
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            transform_origin: TransformOrigin::new(0.0, 0.0),
            ..self.paint.layer()
        })
    }
}

fn raster_layer_scale(transformed_bounds: Rect, local_bounds: Rect) -> (f32, f32) {
    (
        axis_scale(transformed_bounds.width, local_bounds.width).max(0.0),
        axis_scale(transformed_bounds.height, local_bounds.height).max(0.0),
    )
}

fn axis_scale(transformed: f32, local: f32) -> f32 {
    if local.abs() <= f32::EPSILON || (transformed == local && local.is_finite()) {
        1.0
    } else {
        transformed / local
    }
}

#[expect(
    clippy::inline_always,
    reason = "the push walk and the frame step call it: out of line, the dashboard frame took 0.2% more instructions"
)]
#[inline(always)]
pub(super) fn layer_raster_mapping<'a>(
    layer: LayerRef<'_>,
    graphics_layer: &GraphicsLayer,
    transform: &ProjectiveTransform,
    context: &RasterTraversalContext<'a>,
) -> RasterLayerMapping<'a> {
    let paint = Cow::Owned(context.parent_paint.within(graphics_layer));
    let bounds = layer.local_bounds();
    // A node's rect that differs from its layer's bounds in some bit maps on
    // its own: a zero of another sign maps to other bits.
    let node_rect = layer.node_rect();
    let same = |a: f32, b: f32| a.to_bits() == b.to_bits();
    let content_bounds = (!(same(node_rect.x, bounds.x)
        && same(node_rect.y, bounds.y)
        && same(node_rect.width, bounds.width)
        && same(node_rect.height, bounds.height)))
    .then(|| {
        RasterLayerBounds::from_transformed_bounds(transform.bounds_for_rect(node_rect), node_rect)
    });
    raster_layer_mapping(bounds, content_bounds, transform, paint)
}

// `content_bounds` is `None` where the node's draws map as its layer does,
// as an inline node's do.
pub(super) fn raster_layer_mapping<'a>(
    local_bounds: Rect,
    content_bounds: Option<RasterLayerBounds>,
    transform: &ProjectiveTransform,
    paint: Cow<'a, LayerPaint>,
) -> RasterLayerMapping<'a> {
    let transformed_bounds = transform.bounds_for_rect(local_bounds);
    let (scale_x, scale_y) = raster_layer_scale(transformed_bounds, local_bounds);
    let layer_bounds = RasterLayerBounds::from_transformed_bounds(transformed_bounds, local_bounds);

    RasterLayerMapping {
        layer_bounds,
        content_bounds: content_bounds.unwrap_or(layer_bounds),
        transformed_bounds,
        paint,
        scale_x,
        scale_y,
    }
}
