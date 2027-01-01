// The shadows that a layer's own primitives cast.

use cranpose_render_common::{
    layer_shadow::{ShadowRRect, ShadowRamp},
    layer_transform::{apply_layer_to_rect, layer_uniform_scale},
    primitive_emit::draw_shape_params_for_primitive,
};
use cranpose_ui_graphics::{
    BlendMode, CornerRadii, DrawPrimitive, GraphicsLayer, Rect, ShadowPrimitive,
};

use crate::{
    rounded_box::RoundedBox,
    scene::{DrawShape, RasterScene},
    shadow::{ShadowDraw, ShadowPart, ShadowShape},
};

// A blur of half a pixel ramps over the one pixel that an antialiased edge
// ramps over.
const SHARP_BLUR_PIXELS: f32 = 0.5;

fn rounded_box(shape: &DrawShape) -> RoundedBox {
    let rect = shape.rect;
    RoundedBox {
        rect,
        radii: shape
            .outline
            .rounded()
            .map_or(CornerRadii::uniform(0.0), |rounded| {
                rounded.resolve(rect.width, rect.height)
            }),
    }
}

// Draws `part` of `caster` blurred by `blur_pixels` with the brush of
// `painted`.
fn push_blurred(
    scene: &mut RasterScene,
    caster: RoundedBox,
    blur_pixels: f32,
    part: ShadowPart,
    painted: DrawShape,
    clip: Option<Rect>,
) {
    let CornerRadii {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    } = caster.radii;
    let radii = [top_left, top_right, bottom_right, bottom_left];
    let blur = blur_pixels.max(SHARP_BLUR_PIXELS);
    let Some(blurred) = ShadowRRect::drop_shadow(caster.rect, radii, blur) else {
        return;
    };
    scene.push_shadow(ShadowDraw {
        shape: ShadowShape {
            blurred,
            ramp: ShadowRamp::Blur,
            part,
        },
        brush: painted.brush,
        brush_area: painted.rect,
        blend_mode: painted.blend_mode,
        snap_anchor: None,
        clip,
    });
}

// Out of line: a shadow places its shapes at four calls, and a copy at each
// took 7 KB of a board's flash.
#[inline(never)]
fn place_shape(
    primitive: &DrawPrimitive,
    layer_bounds: Rect,
    layer: &GraphicsLayer,
    blend_mode: BlendMode,
) -> Option<DrawShape> {
    draw_shape_params_for_primitive(primitive, layer_bounds, layer, None, blend_mode)
        .map(DrawShape::of_params)
}

pub(super) fn push_shadow_primitive(
    primitive: &ShadowPrimitive,
    layer_bounds: Rect,
    layer: &GraphicsLayer,
    clip: Option<Rect>,
    scene: &mut RasterScene,
) {
    let place = |primitive: &DrawPrimitive, blend_mode: BlendMode| {
        place_shape(primitive, layer_bounds, layer, blend_mode)
    };
    let scale = layer_uniform_scale(layer);
    match primitive {
        ShadowPrimitive::Drop {
            shape,
            cutout,
            blur_radius,
            blend_mode,
        } => {
            let Some(painted) = place(shape, *blend_mode) else {
                return;
            };
            let blur_pixels = blur_radius * scale;
            let part = match cutout {
                Some(cutout) => match place(cutout, BlendMode::DstOut) {
                    Some(cutout) => ShadowPart::Outside(rounded_box(&cutout)),
                    None => return,
                },
                None if blur_pixels <= f32::EPSILON => {
                    scene.push_draw_shape(DrawShape { clip, ..painted });
                    return;
                }
                None => ShadowPart::Whole,
            };
            push_blurred(
                scene,
                rounded_box(&painted),
                blur_pixels,
                part,
                painted,
                clip,
            );
        }
        ShadowPrimitive::Inner {
            fill,
            cutout,
            blur_radius,
            blend_mode,
            clip_rect,
        } => {
            let own_clip = apply_layer_to_rect(
                clip_rect.translate(layer_bounds.x, layer_bounds.y),
                layer_bounds,
                layer,
            );
            let Some(clip) = clip.map_or(Some(own_clip), |clip| clip.intersect(own_clip)) else {
                return;
            };
            let Some(painted) = place(fill, *blend_mode) else {
                return;
            };
            let Some(cutout) = place(cutout, BlendMode::DstOut) else {
                return;
            };
            let part = ShadowPart::LeftOf(rounded_box(&painted));
            push_blurred(
                scene,
                rounded_box(&cutout),
                blur_radius * scale,
                part,
                painted,
                Some(clip),
            );
        }
    }
}
