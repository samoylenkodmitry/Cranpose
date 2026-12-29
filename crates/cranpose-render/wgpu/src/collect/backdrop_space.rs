// A child whose backdrop must read what lies beneath it in the child's own
// space, under a transform or a composite that is not plain.

use cranpose_render_common::{
    graph::ProjectiveTransform, layer_composition::content_alpha, primitive_emit::resolve_clip,
    scene_store::LayerRef,
};
use cranpose_ui_graphics::{
    BlendMode, GraphicsLayer, Point, RenderEffect, is_liquid_glass_content_mask,
    opaque_resting_liquid_glass,
};

use super::{
    ChildExtras, ChildLayer, WalkContext, assign_shadow_anchor, direct_translation,
    rigid_snap::rigid_snap_anchor, rounded_clip_for_layer, uniform_scale_translation,
};
use crate::{
    scene::{BackdropLayer, LayerRoundedClip},
    scenes::{SceneWriter, ShadowMark},
};

#[inline]
pub(super) fn is_empty_opaque_resting_glass_graphics(
    child: LayerRef<'_>,
    graphics: &GraphicsLayer,
) -> bool {
    child.items().next().is_none()
        && graphics
            .backdrop_effect
            .as_ref()
            .is_some_and(|effect| opaque_resting_liquid_glass(effect).is_some())
}

#[inline(never)]
pub(super) fn push_backdrop_layer(
    layer: LayerRef<'_>,
    offset: Point,
    context: &WalkContext<'_>,
    scene: &mut SceneWriter<'_, '_>,
) {
    let Some(effect) = layer.backdrop() else {
        return;
    };
    let rect = layer.local_bounds().translate(offset.x, offset.y);
    let clip = resolve_clip(
        context.visual_clip,
        layer
            .visual_clip_rect()
            .map(|clip| clip.translate(offset.x, offset.y)),
    );
    let rounded_clip =
        rounded_clip_for_layer(layer, layer.graphics_layer()).map(|clip| LayerRoundedClip {
            rect: clip.rect.translate(offset.x, offset.y),
            radii: clip.radii,
        });
    let snap_anchor = context
        .snap_anchor
        .unwrap_or_else(|| rigid_snap_anchor(rect));
    scene.push_backdrop_layer(BackdropLayer {
        node_id: layer.node_id(),
        alpha: content_alpha(layer.graphics_layer()) * context.settings.paint.alpha,
        rect,
        clip,
        reach: context.visual_clip,
        rounded_clip,
        snap_anchor: Some(snap_anchor),
        effect: effect.clone(),
        z_index: 0,
    });
}

// The effect, backdrop and alpha a child composites with.
pub(super) struct ChildEffects {
    pub(super) effect: Option<RenderEffect>,
    pub(super) backdrop: Option<RenderEffect>,
    pub(super) alpha: f32,
}

// The effects of a child that composites `graphics`'s layer at `alpha`. A
// layer that draws nothing drops a content mask, and its inactive
// liquid-glass backdrop whose resting tint is fully opaque becomes a
// foreground shader effect: it skips backdrop capture and does not mark
// enclosing layers as backdrop containers.
pub(super) fn resting_glass_effects(
    graphics: &GraphicsLayer,
    alpha: f32,
    backdrop_alpha: f32,
    draws_nothing: impl FnOnce() -> bool,
) -> ChildEffects {
    let effect = graphics.render_effect.as_ref();
    let backdrop = graphics.backdrop_effect.as_ref();
    let plain = || ChildEffects {
        effect: effect.cloned(),
        backdrop: backdrop.cloned(),
        alpha,
    };
    if !(effect.is_some_and(is_content_mask) || backdrop.is_some()) || !draws_nothing() {
        return plain();
    }
    let effect = effect.filter(|effect| !is_content_mask(effect));
    if effect.is_some()
        || alpha.to_bits() != 1.0_f32.to_bits()
        || graphics.blend_mode != BlendMode::SrcOver
    {
        return ChildEffects {
            effect: effect.cloned(),
            backdrop: backdrop.cloned(),
            alpha,
        };
    }
    let backdrop = backdrop.filter(|_| backdrop_alpha != 0.0);
    match backdrop.and_then(opaque_resting_liquid_glass) {
        Some(terminal) => ChildEffects {
            effect: Some(terminal.clone()),
            backdrop: None,
            alpha: backdrop_alpha,
        },
        None => ChildEffects {
            effect: None,
            backdrop: backdrop.cloned(),
            alpha,
        },
    }
}

fn is_content_mask(effect: &RenderEffect) -> bool {
    matches!(effect, RenderEffect::Shader { shader } if is_liquid_glass_content_mask(shader))
}

// Pushes into `parent` `child`, which has a backdrop: in a layer of its own
// space when its backdrop must read beneath it there, with the shadows
// pushed since `shadows_before` anchored as it snaps, and its backdrop among
// `parent`'s backdrops when it composites plainly.
#[inline(never)]
pub(super) fn push_backdrop_child(
    (mut child, mut extras): (ChildLayer, ChildExtras),
    shadows_before: ShadowMark,
    parent: &mut SceneWriter<'_, '_>,
) {
    wrap_backdrop_in_own_space((&mut child, &mut extras), parent);
    assign_shadow_anchor(parent.bank(), shadows_before, child.snap_anchor);
    detach_flat_backdrop((&mut child, &mut extras), parent);
    parent.push_child(child, extras);
}

// Wraps `child` in place in a layer of its own space, a layer beneath
// `parent`, when its backdrop must read beneath it there: the child goes
// into the wrapper's content.
fn wrap_backdrop_in_own_space(
    (child, extras): (&mut ChildLayer, &mut ChildExtras),
    parent: &mut SceneWriter<'_, '_>,
) {
    if extras.backdrop.is_none()
        || (uniform_scale_translation(child.transform).is_some()
            && child.alpha == 1.0
            && child.blend_mode == BlendMode::SrcOver)
    {
        return;
    }
    let mut wrapper = parent.open_child();
    let outer = ChildLayer {
        z_index: child.z_index,
        node_id: child.node_id,
        local_bounds: child.local_bounds,
        transform: child.transform,
        clip: child.clip,
        corner_radii: None,
        alpha: child.alpha,
        blend_mode: child.blend_mode,
        snap_anchor: child.snap_anchor,
        surface_scale: child.surface_scale,
        content_hash: child.content_hash,
        cache_policy: child.cache_policy,
        in_place: false,
        content: child.content,
        extras: None,
    };
    let outer_extras = ChildExtras {
        backdrop_alpha: 1.0,
        mesh: std::mem::take(&mut extras.mesh),
        ..ChildExtras::default()
    };
    let mut inner = std::mem::replace(child, outer);
    let mut inner_extras = std::mem::replace(extras, outer_extras);
    inner.z_index = wrapper.bank().next_z();
    inner.transform = ProjectiveTransform::identity();
    inner.clip = None;
    inner.alpha = 1.0;
    inner.blend_mode = BlendMode::SrcOver;
    inner.snap_anchor = None;
    inner.surface_scale = 1.0;
    inner.in_place = false;
    detach_flat_backdrop((&mut inner, &mut inner_extras), &mut wrapper);
    wrapper.bank().advance_z();
    wrapper.push_child(inner, inner_extras);
    child.content = wrapper.close();
}

fn detach_flat_backdrop(
    (child, extras): (&mut ChildLayer, &mut ChildExtras),
    scene: &mut SceneWriter<'_, '_>,
) {
    if child.alpha != 1.0
        || child.blend_mode != BlendMode::SrcOver
        || scene.contains_backdrop(child.content)
    {
        return;
    }
    let Some(offset) = direct_translation(child.transform) else {
        return;
    };
    let Some(effect) = extras.backdrop.take() else {
        return;
    };
    scene.push_backdrop_layer(BackdropLayer {
        node_id: child.node_id,
        alpha: extras.backdrop_alpha,
        rect: child.local_bounds.translate(offset.x, offset.y),
        clip: child.clip,
        reach: None,
        rounded_clip: child.rounded_clip().map(|clip| LayerRoundedClip {
            rect: clip.rect.translate(offset.x, offset.y),
            radii: clip.radii,
        }),
        snap_anchor: child.snap_anchor,
        effect,
        z_index: 0,
    });
    child.z_index = scene.bank().next_z();
}
