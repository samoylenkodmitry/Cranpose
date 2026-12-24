// The window's shadow light as the walk of a layer sees it.

use std::cell::OnceCell;

use cranpose_render_common::{
    graph::ProjectiveTransform, layer_shadow::ShadowLight, layer_transform::layer_uniform_scale,
};
use cranpose_ui_graphics::GraphicsLayer;

use super::uniform_scale_translation;

pub(super) enum WalkLight<'a> {
    // A walk over the window itself.
    Window(ShadowLight),
    // The walk of an isolated layer's content, in the layer's own space.
    Layer(LayerLight<'a>),
}

// The light in a layer that `to_outer` places in the walk of `outer`. The
// first shadow that asks for the light works it out, so a layer without one
// pays nothing.
pub(super) struct LayerLight<'a> {
    outer: &'a WalkLight<'a>,
    to_outer: &'a ProjectiveTransform,
    graphics: &'a GraphicsLayer,
    seen: OnceCell<ShadowLight>,
}

impl<'a> WalkLight<'a> {
    pub(super) fn within(
        &'a self,
        to_outer: &'a ProjectiveTransform,
        graphics: &'a GraphicsLayer,
    ) -> Self {
        Self::Layer(LayerLight {
            outer: self,
            to_outer,
            graphics,
            seen: OnceCell::new(),
        })
    }

    pub(super) fn seen(&self) -> ShadowLight {
        match self {
            Self::Window(light) => *light,
            Self::Layer(layer) => *layer.seen.get_or_init(|| layer.work_out()),
        }
    }
}

impl LayerLight<'_> {
    #[cold]
    fn work_out(&self) -> ShadowLight {
        let scale = uniform_scale_translation(*self.to_outer)
            .map_or_else(|| layer_uniform_scale(self.graphics), |(scale, _)| scale);
        self.outer.seen().seen_from(*self.to_outer, scale)
    }
}
