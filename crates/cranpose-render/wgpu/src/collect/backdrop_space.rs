// A child whose backdrop must read what lies beneath it in the child's own
// space, under a transform or a composite that is not plain.

use cranpose_render_common::graph::ProjectiveTransform;
use cranpose_ui_graphics::{
    BlendMode, RenderEffect, is_liquid_glass_content_mask, opaque_resting_liquid_glass,
};

use super::{ChildLayer, direct_translation, uniform_scale_translation};
use crate::{
    frame::draws_nothing,
    scene::{BackdropLayer, LayerRoundedClip},
    scenes::SceneWriter,
};

// Drops a content mask on an empty layer and promotes an inactive liquid-glass
// backdrop whose resting tint is fully opaque into a foreground shader effect
// so it skips backdrop capture and does not mark enclosing layers as backdrop
// containers.
pub(super) fn demote_opaque_resting_glass(child: &mut ChildLayer, scene: &SceneWriter<'_>) {
    if !draws_nothing(scene.view(child.content)) {
        return;
    }
    if matches!(
        child.effect.as_ref(),
        Some(RenderEffect::Shader { shader }) if is_liquid_glass_content_mask(shader)
    ) {
        child.effect = None;
    }
    if child.effect.is_some()
        || child.alpha.to_bits() != 1.0_f32.to_bits()
        || child.blend_mode != BlendMode::SrcOver
    {
        return;
    }
    let Some(backdrop) = child.backdrop.as_ref() else {
        return;
    };
    if child.backdrop_alpha == 0.0 {
        child.backdrop = None;
        return;
    }
    if let Some(terminal) = opaque_resting_liquid_glass(backdrop) {
        let promoted = terminal.clone();
        child.backdrop = None;
        child.effect = Some(promoted);
        child.alpha = child.backdrop_alpha;
    }
}

// Wraps `child` in place in a layer of its own space, a layer beneath
// `parent`, when its backdrop must read beneath it there: the child goes
// into the wrapper's content.
pub(super) fn wrap_backdrop_in_own_space(child: &mut ChildLayer, parent: &mut SceneWriter<'_>) {
    if child.backdrop.is_none()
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
        rounded_clip: None,
        alpha: child.alpha,
        blend_mode: child.blend_mode,
        effect: None,
        backdrop: None,
        backdrop_alpha: 1.0,
        snap_anchor: child.snap_anchor,
        surface_scale: child.surface_scale,
        content_hash: child.content_hash,
        cache_policy: child.cache_policy,
        in_place: false,
        content: child.content,
        mesh: std::mem::take(&mut child.mesh),
    };
    let mut inner = std::mem::replace(child, outer);
    inner.z_index = wrapper.bank().next_z();
    inner.transform = ProjectiveTransform::identity();
    inner.clip = None;
    inner.alpha = 1.0;
    inner.blend_mode = BlendMode::SrcOver;
    inner.snap_anchor = None;
    inner.surface_scale = 1.0;
    inner.in_place = false;
    detach_flat_backdrop(&mut inner, &mut wrapper);
    wrapper.bank().advance_z();
    wrapper.push_child(inner);
    child.content = wrapper.close();
}

pub(super) fn detach_flat_backdrop(child: &mut ChildLayer, scene: &mut SceneWriter<'_>) {
    if child.alpha != 1.0
        || child.blend_mode != BlendMode::SrcOver
        || scene.contains_backdrop(child.content)
    {
        return;
    }
    let Some(offset) = direct_translation(child.transform) else {
        return;
    };
    let Some(effect) = child.backdrop.take() else {
        return;
    };
    scene.push_backdrop_layer(BackdropLayer {
        node_id: child.node_id,
        alpha: child.backdrop_alpha,
        rect: child.local_bounds.translate(offset.x, offset.y),
        clip: child.clip,
        reach: None,
        rounded_clip: child.rounded_clip.map(|clip| LayerRoundedClip {
            rect: clip.rect.translate(offset.x, offset.y),
            radii: clip.radii,
        }),
        snap_anchor: child.snap_anchor,
        effect,
        z_index: 0,
    });
    child.z_index = scene.bank().next_z();
}
