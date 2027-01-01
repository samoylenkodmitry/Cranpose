use cranpose_render_common::graph::quad_bounds;
use cranpose_ui_graphics::{Rect, float::is_finite_positive};

use super::{PassDepth, ShapeTurns, ViewportSnap, ViewportUniformParams};
use crate::{
    geometry::{snap_delta_for_anchor, translate_quad},
    scene::SnapAnchor,
};

// The space a draw lands in: the viewport uniforms it draws under and the
// scale from its scene's logical space to device pixels.
#[derive(Clone, Copy)]
pub(crate) struct DrawSpace {
    pub(crate) viewport: ViewportUniformParams,
    pub(crate) scale: f32,
}

impl DrawSpace {
    // The space with its records counted from `place` in the pass's order.
    pub(crate) fn at_place(self, place: u32) -> Self {
        Self {
            viewport: ViewportUniformParams {
                depth_base: place as f32,
                ..self.viewport
            },
            ..self
        }
    }
}

// How a segment's runs land in the run arena: its draw space, the shift
// into its binding's space, precomputed turns and viewport offset snap, and
// whether the pass draws with the depth buffer.
#[derive(Clone, Copy)]
pub(crate) struct ArenaPlacement {
    pub(crate) space: DrawSpace,
    pub(crate) shift: [f32; 2],
    pub(crate) turns: ShapeTurns,
    pub(crate) snap: ViewportSnap,
    pub(crate) depth: PassDepth,
}

pub(super) fn expand_rect(rect: Rect, margin_x: f32, margin_y: f32) -> Rect {
    Rect {
        x: rect.x - margin_x,
        y: rect.y - margin_y,
        width: rect.width + margin_x * 2.0,
        height: rect.height + margin_y * 2.0,
    }
}

pub(super) fn draw_rect_is_visible_in_viewport(
    rect: Rect,
    clip: Option<Rect>,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> bool {
    if !is_finite_positive(root_scale) {
        return false;
    }
    rect_is_visible_in_rect(rect, clip, viewport.scene_rect(root_scale))
}

pub(super) fn rect_is_visible_in_rect(rect: Rect, clip: Option<Rect>, viewport_rect: Rect) -> bool {
    let visible_rect = match clip {
        Some(clip) => clip.intersect(viewport_rect),
        None => Some(viewport_rect),
    };
    visible_rect.is_some_and(|visible| rect.intersect(visible).is_some())
}

pub(super) fn snapped_quad_bounds(
    quad: [[f32; 2]; 4],
    anchor: Option<SnapAnchor>,
    root_scale: f32,
) -> Rect {
    let snap_delta = anchor.map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    quad_bounds(translate_quad(quad, snap_delta))
}

// The logical rect a draw may touch: its snapped bounds within its clip,
// `None` when the clip leaves nothing.
pub(crate) fn clipped_bounds(rect: Rect, clip: Option<Rect>) -> Option<Rect> {
    match clip {
        Some(clip) => rect.intersect(clip),
        None => Some(rect),
    }
}
