use std::{borrow::Cow, ops::Range, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::{
    glyph_reach::InkSpread,
    graph::{ProjectiveTransform, TextPrimitiveNode},
    graph_scene::RenderDiagnostics,
    layer_composition::folded_layer_alpha,
    layer_shadow::{ShadowLight, turned_layer_shadow},
    layer_transform::{apply_layer_affine_to_rect, apply_layer_to_rect, layer_uniform_scale},
    primitive_emit::resolve_clip,
    scene_store::{ItemRef, LayerEntry, LayerRef, SceneStore},
    space::scene_of,
    text_decoration::{visit_text_backgrounds, visit_text_lines},
    text_paint::resolve_text_color_without_gradient_fallback,
    text_raster::GlyphInk,
};
use cranpose_ui::text::{SharedTextStyle, TextStyle};
use cranpose_ui_graphics::{
    BlendMode, Color, ColorFilter, GraphicsLayer, LayerShape, Point, Rect, RenderEffect,
    TransformOrigin,
};

use crate::{
    draw::{TextRaster, snap_delta_for_anchor},
    item_clip::ItemClip,
    round_clip::RoundClip,
    rounded_box::RoundedBox,
    scene::{ItemCounts, PassedDown, RasterScene, Subtree, TextDraw},
    style::{
        apply_layer_geometry_to_brush, apply_layer_to_brush, apply_layer_to_color,
        compose_color_filters,
    },
    surface::{SurfacePlacement, scales_and_moves},
};

fn graphics_layer_supports_rigid_snap(layer: &GraphicsLayer) -> bool {
    (layer.scale - 1.0).abs() <= f32::EPSILON
        && (layer.scale_x - 1.0).abs() <= f32::EPSILON
        && (layer.scale_y - 1.0).abs() <= f32::EPSILON
        && layer.rotation_x.abs() <= f32::EPSILON
        && layer.rotation_y.abs() <= f32::EPSILON
        && layer.rotation_z.abs() <= f32::EPSILON
}

fn rigid_snap_anchor(layer_bounds: Rect, layer: &GraphicsLayer) -> Option<Point> {
    if !graphics_layer_supports_rigid_snap(layer) {
        return None;
    }
    let mapped = apply_layer_affine_to_rect(layer_bounds, layer_bounds, layer);
    Some(Point::new(mapped.x, mapped.y))
}

#[derive(Clone, Copy)]
struct PrimitiveRenderContext<'a> {
    layer_bounds: RasterLayerBounds,
    node_layer: &'a GraphicsLayer,
    visual_clip: Option<Rect>,
    motion_context_animated: bool,
    content_offset_translation: bool,
    layer_snap_anchor: Option<Point>,
}

#[derive(Clone)]
struct ContentStyle {
    alpha: f32,
    color_filter: Option<ColorFilter>,
}

impl ContentStyle {
    const PLAIN: Self = Self {
        alpha: 1.0,
        color_filter: None,
    };

    fn under(&self, layer: &GraphicsLayer) -> Self {
        Self {
            alpha: (self.alpha * folded_layer_alpha(layer)).clamp(0.0, 1.0),
            color_filter: compose_color_filters(
                self.color_filter.as_ref(),
                layer.color_filter.as_ref(),
            ),
        }
    }
}

struct RasterTraversalContext<'a> {
    parent_transform: &'a ProjectiveTransform,
    parent_content_style: &'a ContentStyle,
    parent_visual_clip: Option<Rect>,
    inherited_translated_snap_anchor: Option<Point>,
    inherited_translated_content_context: bool,
    diagnostics: &'a RenderDiagnostics,
    light: &'a WalkLight<'a>,
    same_as_before: bool,
    text: &'a TextRaster,
    surface_root: bool,
    in_space: bool,
}

struct Reuse<'a> {
    old: &'a RasterScene,
    cursor: usize,
    pending: Option<(Range<usize>, ItemCounts)>,
}

impl Reuse<'_> {
    fn find(&self, identity: (Option<NodeId>, Option<NodeId>)) -> Option<usize> {
        let records = &self.old.subtrees;
        let at = records.get(self.cursor)?;
        if at.identity == identity {
            return Some(self.cursor);
        }
        records
            .get(at.end)
            .is_some_and(|next| next.identity == identity)
            .then_some(at.end)
    }

    fn copy_later(&mut self, scene: &mut RasterScene, index: usize, end: usize, stop: ItemCounts) {
        match &mut self.pending {
            Some((records, pending_stop)) if records.end == index => {
                records.end = end;
                *pending_stop = stop;
            }
            _ => {
                self.flush(scene);
                self.pending = Some((index..end, stop));
            }
        }
    }

    fn flush(&mut self, scene: &mut RasterScene) {
        if let Some((records, stop)) = self.pending.take() {
            scene.copy_subtrees(self.old, records, stop);
        }
    }
}

fn flush_copies(reuse: &mut Option<Reuse<'_>>, scene: &mut RasterScene) {
    if let Some(reuse) = reuse.as_mut() {
        reuse.flush(scene);
    }
}

fn content_needs_rigid_snap(layer: LayerRef<'_>, translated_content_context: bool) -> bool {
    let (mut draws, mut texts) = (false, false);
    for entry in layer.entries() {
        match entry {
            LayerEntry::Item(ItemRef::Draw(_)) => draws = true,
            LayerEntry::Item(ItemRef::Text(_)) => texts = true,
            LayerEntry::Item(_) | LayerEntry::OwnedLeaf(_) => {}
        }
    }
    (translated_content_context && (draws || texts)) || (draws && texts)
}

fn is_render_effect_supported(_effect: &RenderEffect) -> bool {
    false
}

fn layer_requires_effect_fallback(layer: &GraphicsLayer) -> bool {
    layer
        .render_effect
        .as_ref()
        .is_some_and(|effect| !is_render_effect_supported(effect))
        || layer
            .backdrop_effect
            .as_ref()
            .is_some_and(|effect| !is_backdrop_effect_supported(effect))
        || layer.blend_mode != BlendMode::SrcOver
}

fn report_unsupported_effects(layer: &GraphicsLayer, diagnostics: &RenderDiagnostics) {
    if layer_requires_effect_fallback(layer) {
        warn_unsupported_effects(diagnostics);
    }
}

#[cold]
#[inline(never)]
fn warn_unsupported_effects(diagnostics: &RenderDiagnostics) {
    if diagnostics.claim_warning_once("pixels.unsupported-layer-effect") {
        log::warn!(
            "Pixels renderer does not support render/backdrop effects or non-SrcOver layer blend modes; falling back to base layer rendering"
        );
    }
}

// Where a text node draws: the bounds and transform of its layer, its box
// before the transform and its clip.
#[derive(Clone, Copy)]
struct TextPlacement<'a> {
    bounds: Rect,
    text_rect: Rect,
    layer: &'a GraphicsLayer,
    clip: Option<Rect>,
}

fn push_text_style_draws(
    scene: &mut RasterScene,
    node: &TextPrimitiveNode,
    placement: TextPlacement<'_>,
) {
    let paint = node.paint();
    if paint.plain {
        push_glyphs(
            scene,
            node,
            placement,
            (paint.color, node.text_style.clone(), paint.spread),
        );
    } else {
        push_decorated_text(scene, node, placement);
    }
}

// The glyphs of `node` in `color` and `style`, with ink up to `spread` past
// their outlines. They take the layer's paint where their colors resolve. The
// paint reaches the colors of the style and the spans as well as this one.
fn push_glyphs(
    scene: &mut RasterScene,
    node: &TextPrimitiveNode,
    placement: TextPlacement<'_>,
    (color, style, spread): (Color, SharedTextStyle, InkSpread),
) {
    scene.push_text(TextDraw {
        rect: apply_layer_to_rect(placement.text_rect, placement.bounds, placement.layer),
        snap_anchor: None,
        text: Arc::clone(&node.render_text),
        layout: node.layout.clone(),
        color: color.srgb_8bit(),
        layer_paint: TextDraw::layer_paint_of(placement.layer),
        text_style: style,
        spread,
        scale: layer_uniform_scale(placement.layer),
        ink: GlyphInk::Painted,
        clip: placement.clip.into(),
    });
}

fn push_decorated_text(
    scene: &mut RasterScene,
    node: &TextPrimitiveNode,
    placement: TextPlacement<'_>,
) {
    let (rect, node_layer, text_clip) = (placement.bounds, placement.layer, placement.clip);
    let (text, text_style, layout) = (&node.render_text, &node.text_style, &node.layout);
    let text_rect = placement.text_rect;
    // A line or a box of the text, in layout pixels, where the node draws it.
    let placed = |part: Rect| {
        apply_layer_to_rect(part.translate(text_rect.x, text_rect.y), rect, node_layer)
    };

    visit_text_backgrounds(layout, (&**text).into(), text_style, |part, brush| {
        scene.push_shape(
            placed(part),
            apply_layer_to_brush(brush.clone(), node_layer),
            None,
            text_clip,
            BlendMode::SrcOver,
        );
    });

    let text_color =
        resolve_text_color_without_gradient_fallback(text_style, Color(1.0, 1.0, 1.0, 1.0));
    // The glyphs draw without the shadow and with the brush in the layer's
    // geometry; a style with neither is shared as it is.
    let transformed_text_style =
        if text_style.span_style.shadow.is_none() && text_style.span_style.brush.is_none() {
            text_style.clone()
        } else {
            let mut style = TextStyle::clone(text_style);
            style.span_style.shadow = None;
            style.span_style.brush = text_style
                .span_style
                .brush
                .clone()
                .map(|brush| apply_layer_geometry_to_brush(brush, node_layer));
            SharedTextStyle::new(style)
        };

    if let Some(shadow) = text_style.span_style.shadow {
        let shadow_rect = text_rect.translate(shadow.offset.x, shadow.offset.y);
        let mut shadow_text_style = TextStyle::clone(&transformed_text_style);
        shadow_text_style.span_style.shadow = Some(cranpose_ui::text::Shadow {
            color: apply_layer_to_color(shadow.color, node_layer),
            offset: Point::new(0.0, 0.0),
            blur_radius: shadow.blur_radius,
        });
        scene.push_text(TextDraw {
            rect: apply_layer_to_rect(shadow_rect, rect, node_layer),
            snap_anchor: None,
            text: Arc::clone(text),
            layout: layout.clone(),
            color: Color::TRANSPARENT,
            layer_paint: None,
            spread: InkSpread::of_text(&shadow_text_style, text.span_styles(), layout),
            text_style: SharedTextStyle::new(shadow_text_style),
            scale: layer_uniform_scale(node_layer),
            ink: GlyphInk::Hidden,
            clip: text_clip.into(),
        });
    }

    let spread = InkSpread::of_text(&transformed_text_style, text.span_styles(), layout);
    push_glyphs(
        scene,
        node,
        placement,
        (text_color, transformed_text_style, spread),
    );

    visit_text_lines(
        layout,
        (&**text).into(),
        text_style,
        text_color,
        |part, brush| {
            scene.push_pixel_snapped_shape(
                placed(part),
                apply_layer_to_brush(brush.clone(), node_layer),
                None,
                text_clip,
                BlendMode::SrcOver,
            );
        },
    );
}

pub(crate) fn build_raster_scene(
    store: &SceneStore,
    diagnostics: &RenderDiagnostics,
    scale: f32,
    text: &TextRaster,
) -> RasterScene {
    let mut scene = RasterScene::new();
    fill_raster_scene(&mut scene, store, diagnostics, scale, None, text);
    scene
}

mod backdrop_blur;
mod draw_child;
mod in_place;
mod layer_shadow;
mod layer_surface;
mod shape_shadow;
mod space;

#[cfg(test)]
use backdrop_blur::extract_backdrop_blur;
use backdrop_blur::{is_backdrop_effect_supported, push_backdrop_blur_of, resolve_layer_radii};
#[cfg(test)]
pub(crate) use draw_child::push_draw_primitive;
use draw_child::{render_draw_child, render_owned_leaf};
pub(crate) use in_place::{Changed, InPlaceUpdate, PushRoot, UpdatedReach};
use layer_shadow::{push_layer_shadow, push_shadow_passes};
use layer_surface::{LayerPixels, push_layer_surface};
use space::push_seen_surfaces;

// What the window's shadow light comes from: the root's size in device
// pixels and the scale.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct LightSource {
    width: f32,
    height: f32,
    scale: f32,
}

impl LightSource {
    fn of(store: &SceneStore, scale: f32) -> Self {
        let bounds = store.root_layer().map_or_default(LayerRef::local_bounds);
        Self {
            width: bounds.width * scale,
            height: bounds.height * scale,
            scale,
        }
    }
}

// The window's shadow light as a walk sees it. The walk works it out only for
// a layer that casts a shadow.
enum WalkLight<'a> {
    // A walk over the window's own pixels.
    Window(LightSource),
    // The walk of a layer that lands in the walk of another light as a surface.
    Surface(&'a Self, &'a SurfacePlacement),
}

impl WalkLight<'_> {
    fn seen(&self) -> ShadowLight {
        match self {
            Self::Window(source) => {
                ShadowLight::for_window(source.width, source.height, source.scale, 1.0)
            }
            Self::Surface(outer, placement) => outer.seen().seen_from(placement.to_outer(), 1.0),
        }
    }

    // The scale of the scene.
    fn scale(&self) -> f32 {
        match self {
            Self::Window(source) => source.scale,
            Self::Surface(outer, _) => outer.scale(),
        }
    }
}

pub(crate) fn fill_raster_scene(
    scene: &mut RasterScene,
    store: &SceneStore,
    diagnostics: &RenderDiagnostics,
    scale: f32,
    previous: Option<&RasterScene>,
    text: &TextRaster,
) {
    scene.keep_pictures(previous);
    scene.clear();
    let light = LightSource::of(store, scale);
    scene.start = Some(light);
    let mut reuse = previous.map(|old| Reuse {
        old,
        cursor: 0,
        pending: None,
    });
    let Some(root) = store.root_layer() else {
        scene.pictures.clear();
        return;
    };
    populate_draws_from_graph(
        Subtree::Layer(root),
        scene,
        &RasterTraversalContext {
            parent_transform: &ProjectiveTransform::uniform_scale(scale),
            parent_content_style: &ContentStyle::PLAIN,
            parent_visual_clip: None,
            inherited_translated_snap_anchor: None,
            inherited_translated_content_context: false,
            diagnostics,
            light: &WalkLight::Window(light),
            same_as_before: previous.is_some_and(|old| old.start == scene.start),
            text,
            surface_root: false,
            in_space: false,
        },
        &mut reuse,
    );
    flush_copies(&mut reuse, scene);
    scene.pictures.clear();
}

#[derive(Clone, Copy)]
struct RasterLayerBounds {
    device_origin: Point,
    local_bounds: Rect,
}

impl RasterLayerBounds {
    fn from_transformed_bounds(transformed_bounds: Rect, local_bounds: Rect) -> Self {
        Self {
            device_origin: Point::new(transformed_bounds.x, transformed_bounds.y),
            local_bounds,
        }
    }

    fn raster_rect(self) -> Rect {
        Rect {
            x: self.device_origin.x,
            y: self.device_origin.y,
            width: self.local_bounds.width,
            height: self.local_bounds.height,
        }
    }
}

struct RasterLayerMapping<'a> {
    layer_bounds: RasterLayerBounds,
    content_bounds: RasterLayerBounds,
    transformed_bounds: Rect,
    content_style: Cow<'a, ContentStyle>,
    scale_x: f32,
    scale_y: f32,
}

const PLAIN_CONTENT_LAYER: GraphicsLayer = GraphicsLayer {
    transform_origin: TransformOrigin::new(0.0, 0.0),
    ..GraphicsLayer::DEFAULT
};

impl RasterLayerMapping<'_> {
    fn draws_plain(&self) -> bool {
        self.content_style.alpha == 1.0
            && self.content_style.color_filter.is_none()
            && self.scale_x == 1.0
            && self.scale_y == 1.0
    }

    // The layer a node's draws take under this mapping: the plain one when
    // they draw as they were recorded.
    fn content_layer(&self) -> Cow<'static, GraphicsLayer> {
        if self.draws_plain() {
            return Cow::Borrowed(&PLAIN_CONTENT_LAYER);
        }
        Cow::Owned(GraphicsLayer {
            alpha: self.content_style.alpha,
            color_filter: self.content_style.color_filter.clone(),
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            transform_origin: TransformOrigin::new(0.0, 0.0),
            ..GraphicsLayer::default()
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
fn layer_raster_mapping<'a>(
    layer: LayerRef<'_>,
    graphics_layer: &GraphicsLayer,
    transform: &ProjectiveTransform,
    context: &RasterTraversalContext<'a>,
) -> RasterLayerMapping<'a> {
    // A draw group's layer copies the paint of the node whose draws it
    // holds, which reaches it here already.
    let content_style = if layer.draw_phase().is_some() {
        Cow::Borrowed(context.parent_content_style)
    } else {
        Cow::Owned(context.parent_content_style.under(graphics_layer))
    };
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
    raster_layer_mapping(bounds, content_bounds, transform, content_style)
}

// `content_bounds` is `None` where the node's draws map as its layer does,
// as an inline node's do.
fn raster_layer_mapping<'a>(
    local_bounds: Rect,
    content_bounds: Option<RasterLayerBounds>,
    transform: &ProjectiveTransform,
    content_style: Cow<'a, ContentStyle>,
) -> RasterLayerMapping<'a> {
    let transformed_bounds = transform.bounds_for_rect(local_bounds);
    let (scale_x, scale_y) = raster_layer_scale(transformed_bounds, local_bounds);
    let layer_bounds = RasterLayerBounds::from_transformed_bounds(transformed_bounds, local_bounds);

    RasterLayerMapping {
        layer_bounds,
        content_bounds: content_bounds.unwrap_or(layer_bounds),
        transformed_bounds,
        content_style,
        scale_x,
        scale_y,
    }
}

// Out of line, as are the surface and a text's draw: inlined, their locals
// would take room on the stack at every layer nesting level of the walk,
// which recurses through `push_layer_items`. A child's other draws stay
// inline: out of line, the ESP32-S3 demo waited longer for their code.
#[inline(never)]
fn push_layer_underlays(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    mapping: &RasterLayerMapping<'_>,
    transform: &ProjectiveTransform,
    (parent_visual_clip, visual_clip): (Option<Rect>, Option<Rect>),
    light: &WalkLight<'_>,
) {
    push_layer_shadow_of(scene, layer, mapping, transform, parent_visual_clip, light);
    push_backdrop_blur_of(scene, layer, mapping, visual_clip);
}

fn push_layer_shadow_of(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    mapping: &RasterLayerMapping<'_>,
    transform: &ProjectiveTransform,
    parent_visual_clip: Option<Rect>,
    light: &WalkLight<'_>,
) {
    let graphics_layer = layer.graphics_layer();
    if graphics_layer.shadow_elevation <= 0.0 {
        return;
    }
    let shadow_clip = resolve_clip(
        parent_visual_clip,
        layer
            .shadow_clip()
            .map(|clip| transform.bounds_for_rect(clip)),
    );
    let light = light.seen();
    if let Some(turned) =
        turned_layer_shadow(graphics_layer, layer.local_bounds(), *transform, light)
    {
        push_shadow_passes(scene, turned, shadow_clip);
        return;
    }
    let shadow_layer = GraphicsLayer {
        alpha: graphics_layer.alpha,
        scale_x: mapping.scale_x,
        scale_y: mapping.scale_y,
        transform_origin: TransformOrigin::new(0.0, 0.0),
        shadow_elevation: graphics_layer.shadow_elevation,
        ambient_shadow_color: graphics_layer.ambient_shadow_color,
        spot_shadow_color: graphics_layer.spot_shadow_color,
        shape: graphics_layer.shape,
        ..GraphicsLayer::default()
    };
    push_layer_shadow(
        scene,
        &shadow_layer,
        mapping.layer_bounds,
        mapping.transformed_bounds,
        shadow_clip,
        light,
    );
}

fn populate_draws_from_graph(
    subtree: Subtree<'_>,
    scene: &mut RasterScene,
    context: &RasterTraversalContext<'_>,
    reuse: &mut Option<Reuse<'_>>,
) {
    // The end of the layer's old record and where the old scene holds what
    // the layer passed down then.
    let mut before = None;
    if let Some(reuse) = reuse.as_mut()
        && let Some(index) = reuse.find(subtree.identity())
        && let Some(record) = reuse.old.subtrees.get(index)
    {
        // The layer's number covers its subtree, save its placement.
        let changes = subtree.changes();
        if context.same_as_before
            && record.changes.same_subtree(changes)
            && record.changes.same_place(changes)
        {
            let (end, stop) = (record.end, record.stop);
            reuse.cursor = end;
            reuse.copy_later(scene, index, end, stop);
            return;
        }
        reuse.cursor = index + 1;
        before = Some((record.end, record.passed_down));
    }
    flush_copies(reuse, scene);
    let record = scene.open_subtree(subtree);
    match subtree {
        Subtree::Layer(layer) => push_layer_items(
            layer,
            scene,
            context,
            record,
            before.and_then(|(_, passed_down)| passed_down),
            reuse,
        ),
        Subtree::Inline(inline) => push_inline_items(inline, scene, context),
    }
    flush_copies(reuse, scene);
    scene.close_subtree(record);
    if let (Some(reuse), Some((end, _))) = (reuse.as_mut(), before) {
        reuse.cursor = end;
    }
}

fn push_layer_items(
    layer: LayerRef<'_>,
    scene: &mut RasterScene,
    context: &RasterTraversalContext<'_>,
    record: usize,
    passed_down_before: Option<usize>,
    reuse: &mut Option<Reuse<'_>>,
) {
    let transform = layer.placement().then(*context.parent_transform);
    let graphics_layer = layer.graphics_layer();
    let mapping = layer_raster_mapping(layer, graphics_layer, &transform, context);
    let raster_content_layer = mapping.content_layer();
    report_unsupported_effects(graphics_layer, context.diagnostics);

    if mapping.transformed_bounds.width <= 0.0 || mapping.transformed_bounds.height <= 0.0 {
        return;
    }

    let visual_clip = resolve_clip(
        context.parent_visual_clip,
        layer
            .visual_clip_rect()
            .map(|clip| transform.bounds_for_rect(clip)),
    );
    let effective_translated_content_context =
        context.inherited_translated_content_context || layer.translated_content_context();
    let (translated_snap_anchor, layer_snap_anchor) =
        layer_snap_anchors(layer, context, &transform, &mapping, &raster_content_layer);

    if visual_clip.is_some_and(|clip| clip.is_empty()) {
        scene.note_culled();
        return;
    }

    // A surface's layer casts its shadow and blurs its backdrop in the parent.
    if !context.surface_root {
        let clips = (context.parent_visual_clip, visual_clip);
        push_layer_underlays(scene, layer, &mapping, &transform, clips, context.light);
        if layer.isolation().explicit_offscreen || !scales_and_moves(&transform) {
            push_layer_surface(layer, scene, context, &transform);
            return;
        }
    }

    let is_round = graphics_layer.clip && matches!(graphics_layer.shape, LayerShape::Rounded(_));
    let around = (is_round || scene.round_clip.is_some())
        .then(|| cut_by_corners(scene, layer, &transform, visual_clip, layer_snap_anchor));
    let primitive_context = PrimitiveRenderContext {
        layer_bounds: mapping.content_bounds,
        node_layer: &raster_content_layer,
        visual_clip,
        motion_context_animated: layer.motion_context_animated(),
        content_offset_translation: effective_translated_content_context,
        layer_snap_anchor,
    };
    // A scene draws the surfaces its eye sees in its own space where its
    // first child in 3D comes, far ones first: this renderer keeps no depth
    // between them, and draws a scene behind a doorway flat on its surface.
    let mut surfaces_wait = opens_scene(layer);
    let in_space = context.in_space || surfaces_wait;
    // The outermost translated container whose content a rigid snap carries
    // may be a frame: a push that passes over a node its clip cuts away
    // ends that.
    let frame_root = is_frame_root(layer, context, translated_snap_anchor);
    let culled = frame_root.then_some(scene.culled);
    let entry_ctx = (layer, &transform, translated_snap_anchor, primitive_context);
    let mut children_same_as_before = None;
    for entry in layer.entries() {
        let Some(subtree) = dispatch_layer_entry(entry, entry_ctx, scene, reuse) else {
            continue;
        };
        if let Subtree::Layer(child_layer) = subtree {
            if surfaces_wait && child_layer.has_space() {
                surfaces_wait = false;
                let place = (&transform, visual_clip);
                push_seen_surfaces(layer, scene, context, place, &mapping.content_style, reuse);
            }
            if drawn_by_its_scene(child_layer, in_space) {
                continue;
            }
        }
        let same_as_before = *children_same_as_before.get_or_insert_with(|| {
            let corners = scene.round_clip.clone();
            let clip = corners.map_or_else(|| visual_clip.into(), ItemClip::Round);
            note_passed_down(
                scene,
                record,
                PassedDown {
                    transform,
                    alpha: mapping.content_style.alpha,
                    color_filter: mapping.content_style.color_filter.clone(),
                    clip,
                    snap_anchor: translated_snap_anchor,
                    translated: effective_translated_content_context,
                    framed: frame_root && content_follows_offset(layer),
                },
                context,
                passed_down_before,
                reuse,
            )
        });
        populate_draws_from_graph(
            subtree,
            scene,
            &RasterTraversalContext {
                parent_transform: &transform,
                parent_content_style: &mapping.content_style,
                parent_visual_clip: visual_clip,
                inherited_translated_snap_anchor: translated_snap_anchor,
                inherited_translated_content_context: effective_translated_content_context,
                diagnostics: context.diagnostics,
                light: context.light,
                same_as_before,
                text: context.text,
                surface_root: false,
                in_space,
            },
            reuse,
        );
    }
    scene.forget_frame_if_culled(record, culled);
    if let Some(around) = around {
        scene.round_clip = around;
    }
}

// Cuts what `scene` takes from here on by the round corners of `layer`, whose
// clip is `visual_clip`, and hands back the corners that cut it before. Out of
// line: few layers have a round clip.
#[inline(never)]
fn cut_by_corners(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    transform: &ProjectiveTransform,
    visual_clip: Option<Rect>,
    snap_anchor: Option<Point>,
) -> Option<Arc<RoundClip>> {
    let around = scene.round_clip.take();
    let graphics_layer = layer.graphics_layer();
    let shape = graphics_layer.clip.then(|| {
        let local_bounds = layer.local_bounds();
        let rect = transform.bounds_for_rect(local_bounds);
        let (scale_x, scale_y) = raster_layer_scale(rect, local_bounds);
        // The content of a container that moves it snaps by its offset, which
        // leaves the container's corners where they are.
        let snap = snap_anchor
            .filter(|_| !layer.translated_content_context())
            .map_or_default(snap_delta_for_anchor);
        resolve_layer_radii(graphics_layer, local_bounds, scale_x, scale_y).map(|radii| {
            RoundedBox {
                rect: rect.translate(snap.x, snap.y),
                radii,
            }
        })
    });
    if let Some(rect) = visual_clip {
        scene.round_clip = RoundClip::within(around.as_ref(), rect, shape.flatten());
    }
    around
}

fn dispatch_layer_entry<'a>(
    entry: LayerEntry<'a>,
    (layer, transform, translated_snap_anchor, primitive_context): (
        LayerRef<'a>,
        &ProjectiveTransform,
        Option<Point>,
        PrimitiveRenderContext<'_>,
    ),
    scene: &mut RasterScene,
    reuse: &mut Option<Reuse<'_>>,
) -> Option<Subtree<'a>> {
    let child = match entry {
        LayerEntry::OwnedLeaf(leaf) => {
            flush_copies(reuse, scene);
            render_owned_leaf(
                scene,
                layer,
                leaf,
                transform,
                translated_snap_anchor,
                primitive_context,
            );
            return None;
        }
        LayerEntry::Item(child) => child,
    };
    let Some(subtree) = Subtree::of_child(child) else {
        flush_copies(reuse, scene);
        render_draw_child(scene, child, primitive_context);
        return None;
    };
    Some(subtree)
}

// Whether `layer`, pushed with the translated snap anchor `anchor`, is the
// outermost translated container whose content a rigid snap carries.
fn is_frame_root(
    layer: LayerRef<'_>,
    context: &RasterTraversalContext<'_>,
    anchor: Option<Point>,
) -> bool {
    layer.translated_content_context()
        && !context.inherited_translated_content_context
        && anchor.is_some()
}

// Whether the offset a rigid snap follows is the offset the children of
// `layer` lie past.
fn content_follows_offset(layer: LayerRef<'_>) -> bool {
    layer.translated_content_offset() == layer.content_offset()
}

// Pushes the content of `inline`, a node drawn in its parent's layer,
// placed as the walk of its parent's children, `context`, places a child
// layer that only moves.
fn push_inline_items(
    inline: LayerRef<'_>,
    scene: &mut RasterScene,
    context: &RasterTraversalContext<'_>,
) {
    let transform = inline.placement().then(*context.parent_transform);
    let node_rect = inline.node_rect();
    let content_style = Cow::Borrowed(context.parent_content_style);
    let mapping = raster_layer_mapping(node_rect, None, &transform, content_style);
    if mapping.transformed_bounds.width <= 0.0 || mapping.transformed_bounds.height <= 0.0 {
        return;
    }
    let raster_content_layer = mapping.content_layer();
    let translated = context.inherited_translated_content_context;
    let layer_snap_anchor = context.inherited_translated_snap_anchor.or_else(|| {
        ((translated || !inline.motion_context_animated())
            && content_needs_rigid_snap(inline, translated))
        .then(|| rigid_snap_anchor(mapping.layer_bounds.raster_rect(), &raster_content_layer))
        .flatten()
    });
    let primitive_context = PrimitiveRenderContext {
        layer_bounds: mapping.content_bounds,
        node_layer: &raster_content_layer,
        visual_clip: context.parent_visual_clip,
        motion_context_animated: inline.motion_context_animated(),
        content_offset_translation: translated,
        layer_snap_anchor,
    };
    for child in inline.items() {
        render_draw_child(scene, child, primitive_context);
    }
}

// Whether the children of `layer` lie in the space of the scene that it shows.
fn opens_scene(layer: LayerRef<'_>) -> bool {
    layer.graphics_layer().space.is_some() && scene_of(layer).is_some()
}

fn drawn_by_its_scene(layer: LayerRef<'_>, in_space: bool) -> bool {
    in_space && spaced_outside_a_scene(layer)
}

// Out of line: only a walk within a scene's space reads it.
#[inline(never)]
fn spaced_outside_a_scene(layer: LayerRef<'_>) -> bool {
    layer.graphics_layer().space.is_some() && scene_of(layer).is_none()
}

#[expect(
    clippy::inline_always,
    reason = "the push walk and the frame step call it: out of line, the dashboard frame took 0.2% more instructions"
)]
#[inline(always)]
fn layer_snap_anchors(
    layer: LayerRef<'_>,
    context: &RasterTraversalContext<'_>,
    transform: &ProjectiveTransform,
    mapping: &RasterLayerMapping<'_>,
    content_layer: &GraphicsLayer,
) -> (Option<Point>, Option<Point>) {
    let effective_translated_content_context =
        context.inherited_translated_content_context || layer.translated_content_context();
    let allow_rigid_snap = effective_translated_content_context || !layer.motion_context_animated();
    let boundary_snap_anchor = if !context.inherited_translated_content_context
        && layer.translated_content_context()
        && allow_rigid_snap
    {
        let offset = layer.translated_content_offset();
        rigid_snap_anchor(
            transform.bounds_for_rect(layer.local_bounds().translate(offset.x, offset.y)),
            content_layer,
        )
    } else {
        None
    };
    let translated_snap_anchor = context
        .inherited_translated_snap_anchor
        .or(boundary_snap_anchor);
    // Written as a match: a closure here became a function the walk calls,
    // once the frame step also called this one.
    let layer_snap_anchor = match translated_snap_anchor {
        Some(anchor) => Some(anchor),
        None if allow_rigid_snap
            && content_needs_rigid_snap(layer, effective_translated_content_context) =>
        {
            rigid_snap_anchor(mapping.layer_bounds.raster_rect(), content_layer)
        }
        None => None,
    };
    (translated_snap_anchor, layer_snap_anchor)
}

// Out of line: it runs once for a layer with child layers, and inlined its
// comparison takes room in the walk's code at every layer.
#[inline(never)]
fn note_passed_down(
    scene: &mut RasterScene,
    record: usize,
    passed_down: PassedDown,
    context: &RasterTraversalContext<'_>,
    before: Option<usize>,
    reuse: &Option<Reuse<'_>>,
) -> bool {
    let same = context.same_as_before
        && before.and_then(|at| reuse.as_ref()?.old.passed_down.get(at)) == Some(&passed_down);
    scene.note_passed_down(record, passed_down);
    same
}

#[cfg(test)]
#[path = "tests/pipeline_tests.rs"]
mod tests;
