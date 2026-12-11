//! Whether a child layer puts anything on the surface it composites onto.

use cranpose_ui_graphics::{BlendMode, RenderEffect};

use crate::{collect::ChildLayer, scenes::SceneView};

// Whether the layer's content puts nothing on its surface.
pub(crate) fn draws_nothing(content: SceneView<'_>) -> bool {
    content.draw_ops().is_empty()
        && content.shadow_draws().is_empty()
        && content.children().is_empty()
        && content.backdrop_layers().is_empty()
        && content.effect_layers().is_empty()
}

// Whether `child`, a child of `layer`, puts nothing on its parent's
// surface. A mesh surface does whatever its content draws: its material
// refracts or occludes what lies behind it.
pub(crate) fn composites_nothing(layer: SceneView<'_>, child: &ChildLayer) -> bool {
    child.blend_mode == BlendMode::SrcOver
        && (child.alpha == 0.0
            || (child.mesh.is_empty()
                && draws_nothing(layer.content(child))
                && child
                    .effect
                    .as_ref()
                    .is_none_or(RenderEffect::preserves_transparency)))
}
