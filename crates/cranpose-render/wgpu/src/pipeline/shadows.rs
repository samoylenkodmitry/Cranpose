// The shadows a scene draws: the shadow a layer's elevation casts, and
// the shadows its records draw.

use std::sync::Arc;

use cranpose_render_common::{
    geometry::blur_reach_for_minimum_scale,
    graph::ProjectiveTransform,
    layer_shadow::{LayerShadowGeometry, ShadowLight, layer_shadow_geometry, turned_layer_shadow},
    layer_transform::{apply_layer_to_rect, layer_uniform_scale},
    style_shared::{apply_layer_to_color, scale_corner_radii},
};
use cranpose_ui_graphics::{
    BlendMode, Brush, CornerRadii, DrawPrimitive, GraphicsLayer, LayerShape, Point, Recorded, Rect,
    RoundedCornerShape, ShadowPrimitive, ShapeRecorder, Trapezoid,
};

use super::loose_shape;
use crate::{
    scene::{
        LayerRoundedClip, Placement, RRectShadowDraw, RunDraw, ShadowDraw, ShadowOwner, SnapAnchor,
    },
    scenes::SceneBank,
};

// A scene drawn at fewer device pixels a logical pixel lets the fill of an
// inner shadow fade at its edge.
const SMALLEST_SCALE: f32 = 0.125;

pub(crate) fn layer_casts_shadow(layer: &GraphicsLayer) -> bool {
    layer.shadow_elevation > 0.0
}

pub(crate) fn push_layer_shadow(
    scene: &mut SceneBank,
    layer: &GraphicsLayer,
    layer_bounds: Rect,
    transformed_bounds: Rect,
    clip: Option<Rect>,
    (light, paint): (ShadowLight, &GraphicsLayer),
) {
    if !layer_casts_shadow(layer) {
        return;
    }
    let caster = match layer.shape {
        LayerShape::Rectangle => None,
        LayerShape::Rounded(shape) => {
            let scale = layer_uniform_scale(layer).max(0.1);
            let resolved = shape.resolve(layer_bounds.width, layer_bounds.height);
            Some(RoundedCornerShape::with_radii(scale_corner_radii(
                resolved, scale,
            )))
        }
    };
    let geometry = layer_shadow_geometry(layer, transformed_bounds, caster, light);
    push_shadow_passes(scene, geometry, clip, paint);
}

// The shadow of a layer of `bounds` that `transform` places in the box
// `placed`, turned as the layer is.
pub(crate) fn push_isolated_layer_shadow(
    scene: &mut SceneBank,
    layer: &GraphicsLayer,
    (bounds, placed): (Rect, Rect),
    transform: ProjectiveTransform,
    clip: Option<Rect>,
    (light, paint): (ShadowLight, &GraphicsLayer),
) {
    match turned_layer_shadow(layer, bounds, transform, light) {
        Some(geometry) => push_shadow_passes(scene, geometry, clip, paint),
        None => push_layer_shadow(scene, layer, bounds, placed, clip, (light, paint)),
    }
}

fn push_shadow_passes(
    scene: &mut SceneBank,
    geometry: LayerShadowGeometry,
    clip: Option<Rect>,
    paint: &GraphicsLayer,
) {
    let painted = paint.alpha < 1.0 || paint.color_filter.is_some();
    for (shadow, color) in geometry.passes() {
        let color = if painted {
            apply_layer_to_color(color, paint)
        } else {
            color
        };
        scene.push_rrect_shadow(RRectShadowDraw {
            shadow,
            color,
            clip,
            snap_anchor: None,
        });
    }
}

pub(super) fn record_shadow_caster(
    recorder: &mut Arc<ShapeRecorder>,
    primitive: &DrawPrimitive,
    layer: &GraphicsLayer,
    blend_mode: BlendMode,
) -> bool {
    let Some(shape) = loose_shape(primitive, layer) else {
        return false;
    };
    record_caster(recorder, shape, blend_mode)
}

fn record_caster(
    recorder: &mut Arc<ShapeRecorder>,
    shape: DrawPrimitive,
    blend_mode: BlendMode,
) -> bool {
    let recorder = Arc::make_mut(recorder);
    let recorded = if blend_mode == BlendMode::SrcOver {
        recorder.push_primitive(shape)
    } else {
        recorder.push_shape_primitive(shape, blend_mode)
    };
    matches!(recorded, Recorded::Shape(_))
}

// A blur scales linearly with the opacity of a single solid fill. The
// composite can scale the result of the blur across frames and cards.
fn record_drop_caster(
    recorder: &mut Arc<ShapeRecorder>,
    primitive: &DrawPrimitive,
    layer: &GraphicsLayer,
    mode: BlendMode,
    radius: f32,
) -> Option<f32> {
    let mut shape = loose_shape(primitive, layer)?;
    let opacity = match &mut shape {
        DrawPrimitive::Rect {
            brush: Brush::Solid(color),
            stroke: None,
            ..
        }
        | DrawPrimitive::RoundRect {
            brush: Brush::Solid(color),
            stroke: None,
            ..
        } if radius > 0.0 && mode == BlendMode::SrcOver && color.3 > 0.0 && color.3 < 1.0 => {
            std::mem::replace(&mut color.3, 1.0)
        }
        _ => 1.0,
    };
    record_caster(recorder, shape, mode).then_some(opacity)
}

// The box, the brush and the resolved corners of a filled rect.
fn filled_box(primitive: &DrawPrimitive) -> Option<(Rect, &Brush, CornerRadii)> {
    match primitive {
        DrawPrimitive::Rect {
            rect,
            brush,
            stroke: None,
        } => Some((*rect, brush, CornerRadii::uniform(0.0))),
        DrawPrimitive::RoundRect {
            rect,
            brush,
            radii,
            stroke: None,
        } => {
            let radii = RoundedCornerShape::with_radii(*radii).resolve(rect.width, rect.height);
            Some((*rect, brush, radii))
        }
        _ => None,
    }
}

// A fill of `rect` and of `reach` around it, painted as `rect` alone is. The
// blur of an inner shadow then finds the fill whole wherever the shadow shows,
// and only the cut-out's edge ramps.
fn fill_around(rect: Rect, brush: &Brush, reach: f32) -> DrawPrimitive {
    let around = Rect {
        x: rect.x - reach,
        y: rect.y - reach,
        width: rect.width + 2.0 * reach,
        height: rect.height + 2.0 * reach,
    };
    if matches!(brush, Brush::Solid(_)) {
        return DrawPrimitive::Rect {
            rect: around,
            brush: brush.clone(),
            stroke: None,
        };
    }
    DrawPrimitive::Trapezoid {
        brush: brush.in_scope(rect).resolved(),
        trapezoid: Trapezoid {
            left: around.x,
            right: around.x + around.width,
            top: [around.y; 2],
            bottom: [around.y + around.height; 2],
            open_left: false,
            open_right: false,
        },
    }
}

// Records the shadow `shadow_prim` casts; its surface is kept under `owner`.
pub(super) fn push_shadow_primitive(
    shadow_prim: &ShadowPrimitive,
    layer_bounds: Rect,
    layer: &GraphicsLayer,
    clip: Option<Rect>,
    snap_anchor: Option<SnapAnchor>,
    owner: Option<ShadowOwner>,
    scene: &mut SceneBank,
) {
    let placement = Placement::at(
        Point::new(layer_bounds.x, layer_bounds.y),
        snap_anchor,
        None,
    );
    match shadow_prim {
        ShadowPrimitive::Drop {
            shape,
            cutout,
            blur_radius,
            blend_mode,
        } => {
            let mut shapes = scene.take_shadow_recorder();
            let Some(opacity) =
                record_drop_caster(&mut shapes, shape, layer, *blend_mode, *blur_radius)
            else {
                return;
            };
            let cutouts = if let Some(cutout) = cutout {
                let mut recorder = scene.take_shadow_recorder();
                if !record_shadow_caster(&mut recorder, cutout, layer, BlendMode::DstOut) {
                    return;
                }
                RunDraw::whole(recorder, placement.clone())
            } else {
                None
            };
            scene.push_shadow_draw(ShadowDraw {
                owner,
                shapes: RunDraw::whole(shapes, placement),
                post_blur_cutouts: cutouts,
                texts: vec![],
                blur_radius: *blur_radius,
                opacity,
                clip,
                rounded_clip: None,
                z_index: 0,
            });
        }
        ShadowPrimitive::Inner {
            fill,
            cutout,
            blur_radius,
            blend_mode,
            clip_rect,
        } => {
            let abs_clip = clip_rect.translate(layer_bounds.x, layer_bounds.y);
            let transformed_clip = apply_layer_to_rect(abs_clip, layer_bounds, layer);
            let Some(shadow_clip) = clip.map_or(Some(transformed_clip), |parent_clip| {
                parent_clip.intersect(transformed_clip)
            }) else {
                return;
            };
            let mut shapes = scene.take_shadow_recorder();
            let boxed = filled_box(fill);
            let wide = boxed.map(|(rect, brush, _)| {
                let reach = blur_reach_for_minimum_scale(*blur_radius, SMALLEST_SCALE);
                fill_around(rect, brush, reach)
            });
            if !record_shadow_caster(
                &mut shapes,
                wide.as_ref().unwrap_or(fill),
                layer,
                *blend_mode,
            ) || !record_shadow_caster(&mut shapes, cutout, layer, BlendMode::DstOut)
            {
                return;
            }
            scene.push_shadow_draw(ShadowDraw {
                owner,
                shapes: RunDraw::whole(shapes, placement),
                post_blur_cutouts: None,
                texts: vec![],
                blur_radius: *blur_radius,
                opacity: 1.0,
                clip: Some(shadow_clip),
                rounded_clip: boxed.map(|(rect, _, radii)| LayerRoundedClip {
                    rect: rect.translate(layer_bounds.x, layer_bounds.y),
                    radii: [
                        radii.top_left,
                        radii.top_right,
                        radii.bottom_left,
                        radii.bottom_right,
                    ],
                }),
                z_index: 0,
            });
        }
    }
}
