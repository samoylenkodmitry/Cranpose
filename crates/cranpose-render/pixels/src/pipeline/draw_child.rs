// How a layer's own primitives, draw runs and text become raster items.

use cranpose_render_common::{
    glyph_reach::InkSpread,
    graph::{DrawPrimitiveNode, ProjectiveTransform, TextPrimitiveNode},
    primitive_emit::{
        DrawPrimitiveSink, ImageDrawParams, PrimitiveClipSpace, ShapeDrawParams, TextDrawParams,
        emit_draw_primitive, resolve_primitive_clip,
    },
    scene_store::{ItemRef, LayerRef, OwnedLeaf},
    text_raster::GlyphInk,
};
use cranpose_ui_graphics::{BlendMode, DrawPrimitive, GraphicsLayer, Point, Rect};

use super::{
    LayerDraws, PrimitiveRenderContext, PushRoot, RasterLayerBounds, TextPlacement,
    push_text_style_draws, rigid_snap_anchor, shape_shadow::push_shadow_primitive,
};
use crate::scene::{ImageDraw, ImagePlace, RasterScene, TextDraw};

#[inline(never)]
fn transform_bounds(transform: &ProjectiveTransform, rect: Rect) -> Rect {
    transform.bounds_for_rect(rect)
}

// Pushes the owned leaves of `layer` that `alone` names, each over the old
// items that the scene notes for it in the layer's record at `record`.
#[inline(never)]
pub(super) fn push_leaves_alone(
    alone: &[PushRoot],
    record: usize,
    layer: LayerDraws<'_, '_>,
    scene: &mut RasterScene,
) {
    let owned = layer.0.owned_leaves();
    for slot in alone.iter().filter_map(PushRoot::leaf) {
        if let Some(&leaf) = owned.get(slot.index())
            && scene.rewrite_leaf(record, slot)
        {
            render_owned_leaf(scene, leaf, layer);
            scene.end_leaf();
        }
    }
}

#[inline(never)]
pub(super) fn render_owned_leaf(
    scene: &mut RasterScene,
    leaf: OwnedLeaf,
    (layer, transform, translated_snap_anchor, primitive_context): LayerDraws<'_, '_>,
) {
    let range = leaf.item_range();
    let size = leaf.size();
    if range.is_empty() || size.width <= 0.0 || size.height <= 0.0 {
        return;
    }
    let content_offset = layer.content_offset();
    let bounds = leaf
        .bounds_in_parent()
        .translate(content_offset.x, content_offset.y);
    let transformed_bounds = transform_bounds(transform, bounds);
    let layer_bounds =
        RasterLayerBounds::from_transformed_bounds(transformed_bounds, leaf.node_rect());
    let leaf_snap_anchor = translated_snap_anchor.or_else(|| {
        (primitive_context.content_offset_translation && leaf.pixel_sensitive())
            .then(|| rigid_snap_anchor(transformed_bounds, primitive_context.node_layer))
            .flatten()
    });
    let leaf_context = PrimitiveRenderContext {
        layer_bounds,
        layer_snap_anchor: leaf_snap_anchor,
        ..primitive_context
    };
    for item in layer.items_in(range) {
        render_draw_child(scene, item, leaf_context);
    }
}

#[inline(never)]
pub(super) fn render_draw_child(
    scene: &mut RasterScene,
    child: ItemRef<'_>,
    context: PrimitiveRenderContext<'_>,
) {
    // The items the child pushes snap as its layer does.
    scene.snap_anchor = context.layer_snap_anchor;
    match child {
        ItemRef::Draw(draw) => render_graph_draw(scene, draw, context),
        ItemRef::Text(text) => render_graph_text_item(scene, text, context),
        ItemRef::Run(run) => {
            let rect = context.layer_bounds.raster_rect();
            run.for_each_primitive(|primitive| {
                push_run_primitive(scene, &primitive, rect, context);
            });
        }
        ItemRef::Shape(shape) => {
            let rect = context.layer_bounds.raster_rect();
            for primitive in shape.primitives() {
                push_run_primitive(scene, &primitive, rect, context);
            }
        }
        ItemRef::Layer(_) | ItemRef::Leaf(_) => {}
    }
    scene.snap_anchor = None;
}

// Pushes a primitive of a draw run or a shape item, which the layer's
// visual clip cuts.
fn push_run_primitive(
    scene: &mut RasterScene,
    primitive: &DrawPrimitive,
    rect: Rect,
    context: PrimitiveRenderContext<'_>,
) {
    push_draw_primitive(
        primitive,
        rect,
        context.node_layer,
        context.visual_clip,
        scene,
        None,
        context.motion_context_animated || context.content_offset_translation,
    );
}

fn render_graph_draw(
    scene: &mut RasterScene,
    draw: &DrawPrimitiveNode,
    context: PrimitiveRenderContext<'_>,
) {
    let rect = context.layer_bounds.raster_rect();
    let effective_clip = resolve_primitive_clip(
        draw.clip,
        rect,
        context.node_layer,
        context.visual_clip,
        PrimitiveClipSpace::LayerTransformed,
    );
    if effective_clip.is_some_and(|clip| clip.is_empty()) {
        scene.note_culled();
        return;
    }
    push_draw_primitive(
        &draw.primitive,
        rect,
        context.node_layer,
        effective_clip,
        scene,
        None,
        context.motion_context_animated || context.content_offset_translation,
    );
}

fn render_graph_text_item(
    scene: &mut RasterScene,
    text: &TextPrimitiveNode,
    context: PrimitiveRenderContext<'_>,
) {
    render_graph_text(
        scene,
        text,
        context.layer_bounds,
        context.node_layer,
        context.visual_clip,
    );
}

// Out of line for the walk's stack, as `push_layer_shadow_of` tells.
#[inline(never)]
fn render_graph_text(
    scene: &mut RasterScene,
    text: &TextPrimitiveNode,
    layer_bounds: RasterLayerBounds,
    node_layer: &GraphicsLayer,
    visual_clip: Option<Rect>,
) {
    let rect = layer_bounds.raster_rect();
    let text_rect = Rect {
        x: rect.x + text.rect.x,
        y: rect.y + text.rect.y,
        width: text.rect.width,
        height: text.rect.height,
    };
    let text_clip = resolve_primitive_clip(
        text.clip(),
        rect,
        node_layer,
        visual_clip,
        PrimitiveClipSpace::LayerTransformed,
    );
    if text_clip.is_some_and(|clip| clip.is_empty()) {
        scene.note_culled();
        return;
    }

    let placement = TextPlacement {
        bounds: rect,
        text_rect,
        layer: node_layer,
        clip: text_clip,
    };
    push_text_style_draws(scene, text, placement);
}

fn push_draw_primitive(
    primitive: &DrawPrimitive,
    layer_bounds: Rect,
    layer: &GraphicsLayer,
    clip: Option<Rect>,
    scene: &mut RasterScene,
    blend_mode: Option<BlendMode>,
    motion_context_animated: bool,
) {
    struct SceneEmitter<'a> {
        scene: &'a mut RasterScene,
    }

    impl DrawPrimitiveSink for SceneEmitter<'_> {
        fn push_shape(&mut self, params: ShapeDrawParams) {
            self.scene.push_shape_params(params);
        }

        fn push_image(&mut self, params: ImageDrawParams) {
            self.scene.push_image(ImageDraw {
                rect: params.rect,
                snap_anchor: None,
                image: params.image,
                alpha: params.alpha,
                color_filter: params.color_filter,
                sampling: params.sampling,
                clip: params.clip,
                blend_mode: params.blend_mode,
                src_rect: params.src_rect,
                place: ImagePlace::Flat,
            });
        }

        fn push_shadow(
            &mut self,
            shadow_primitive: &cranpose_ui_graphics::ShadowPrimitive,
            layer_bounds: Rect,
            layer: &GraphicsLayer,
            clip: Option<Rect>,
        ) {
            push_shadow_primitive(shadow_primitive, layer_bounds, layer, clip, self.scene);
        }

        fn push_text(&mut self, params: TextDrawParams) {
            let text = params.text.render_string();
            self.scene.push_text(TextDraw {
                rect: params.rect,
                snap_anchor: None,
                text: std::sync::Arc::clone(text),
                spread: InkSpread::of_text(&params.text_style, text.span_styles(), &params.layout),
                layout: params.layout,
                ink: GlyphInk::Painted,
                color: params.color,
                // The draw scope painted the text's color and brush.
                layer_paint: None,
                text_style: params.text_style,
                scale: params.scale,
                clip: params.clip,
            });
        }
    }

    let mut emitter = SceneEmitter { scene };
    emit_draw_primitive(
        primitive,
        layer_bounds,
        layer,
        clip,
        &mut emitter,
        blend_mode,
        motion_context_animated,
    );
}
