//! A layer drawn into pixels of its own, which land in its parent, or on
//! meshes, as one image.

use cranpose_render_common::{
    graph::ProjectiveTransform, scene_store::LayerRef, space::layer_bounds,
};
use cranpose_ui_graphics::{ImageBitmap, Rect};

use super::{ContentStyle, RasterTraversalContext, WalkLight, push_layer_items};
use crate::{
    scene::{Inherited, RasterScene, Subtree},
    surface::{SurfacePlacement, rasterize_surface},
};

#[inline(never)]
pub(super) fn push_layer_surface(
    layer: LayerRef<'_>,
    scene: &mut RasterScene,
    context: &RasterTraversalContext<'_>,
    transform: &ProjectiveTransform,
) {
    let Some(placement) = SurfacePlacement::of(layer_bounds(layer), transform) else {
        return;
    };
    // The surface takes the alpha as it lands, so its items overlap as
    // they would in the layer's own buffer and a mask keeps its alpha.
    let content_style = ContentStyle {
        alpha: 1.0,
        color_filter: context.parent_content_style.color_filter.clone(),
    };
    let drawn = LayerPixels {
        to_pixels: &placement.to_surface,
        width: placement.width,
        height: placement.height,
        content_style: &content_style,
        light: &WalkLight::Surface(context.light, &placement),
        in_space: context.in_space,
    };
    if let Some(image) = drawn.of(layer, context) {
        scene.push_surface_image(
            image,
            placement.rect,
            placement.to_device,
            context.parent_visual_clip,
            context.parent_content_style.alpha,
        );
    }
}

// How a layer draws into pixels of its own.
pub(super) struct LayerPixels<'a> {
    // Maps the layer's coordinates to the pixels.
    pub to_pixels: &'a ProjectiveTransform,
    pub width: u32,
    pub height: u32,
    pub content_style: &'a ContentStyle,
    pub light: &'a WalkLight<'a>,
    // Whether the layer lies in a scene's space.
    pub in_space: bool,
}

impl LayerPixels<'_> {
    #[inline(never)]
    pub(super) fn of(
        &self,
        layer: LayerRef<'_>,
        context: &RasterTraversalContext<'_>,
    ) -> Option<ImageBitmap> {
        // The walk below places the layer by its own transform first.
        let parent_transform = layer.transform_to_parent().inverse()?.then(*self.to_pixels);
        let mut items = RasterScene::new();
        let record = items.open_subtree(Subtree::Layer(layer));
        push_layer_items(
            layer,
            &mut items,
            &RasterTraversalContext {
                parent_transform: &parent_transform,
                parent_content_style: self.content_style,
                parent_visual_clip: Some(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: self.width as f32,
                    height: self.height as f32,
                }),
                inherited_translated_snap_anchor: None,
                inherited_translated_content_context: false,
                diagnostics: context.diagnostics,
                light: self.light,
                inherited: Inherited::Changed,
                text: context.text,
                surface_root: true,
                in_space: self.in_space,
            },
            record,
            None,
            &mut None,
        );
        items.close_subtree(record);
        rasterize_surface(
            &items,
            self.width,
            self.height,
            context.diagnostics,
            context.text,
        )
    }
}
