// The walk beneath a layer whose alpha or color filter falls on all that it
// draws in place, its child layers and their shadows too.

use cranpose_render_common::layer_composition::content_layer_within;
use cranpose_ui_graphics::{CompositingStrategy, GraphicsLayer, RenderHash};

use super::{LayerClip, LayerMotion, Visit, WalkContext, WalkSettings, collect_content};
use crate::scenes::SceneWriter;

// Collects what the layer of `visit` draws in place, its own paint over the one
// around it. A painted layer is rare: its settings take no room in the frames of
// the walk of the others.
#[cold]
#[inline(never)]
pub(super) fn collect_painted(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    clip_mode: LayerClip,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let paint = content_layer_within(visit.graphics, context.settings.paint);
    let settings = WalkSettings {
        paint: &paint,
        retained: None,
        ..*context.settings
    };
    let context = WalkContext {
        settings: &settings,
        ..*context
    };
    collect_content(visit, motion, &context, clip_mode, out)
}

// The paint that the content of the child of `visit` takes from `around` it, and
// the alpha with which the child lands: its own, unless it lays that on each draw,
// and the one around it if it needs a surface, so that its draws overlap as they
// would alone. A child that only turns lays the alpha around it on each draw, as a
// child without a turn does.
#[inline]
pub(super) fn surface_paint<'a>(
    visit: &Visit<'_>,
    around: &'a GraphicsLayer,
    filter: &'a mut Option<GraphicsLayer>,
) -> (&'a GraphicsLayer, f32) {
    let graphics = visit.graphics;
    let own = if graphics.compositing_strategy == CompositingStrategy::ModulateAlpha {
        1.0
    } else {
        GraphicsLayer::composite_alpha_8bit(graphics.alpha)
    };
    let lands_with_alpha = around.alpha < 1.0
        && (visit.layer.needs_surface_with(graphics) || graphics.backdrop_effect.is_some());
    if lands_with_alpha {
        (filter.insert(filter_of(around)), own * around.alpha)
    } else {
        (around, own)
    }
}

// The color filter of `paint` without its alpha.
#[cold]
fn filter_of(paint: &GraphicsLayer) -> GraphicsLayer {
    GraphicsLayer {
        color_filter: paint.color_filter.clone(),
        ..GraphicsLayer::default()
    }
}

// What `paint` adds to the key of a surface's pixels: nothing without a paint.
#[inline]
pub(super) fn paint_key(paint: &GraphicsLayer) -> u64 {
    let alpha = u64::from(paint.alpha.to_bits() ^ 1.0_f32.to_bits());
    let filter = paint.color_filter.as_ref();
    filter.map_or(alpha, |filter| alpha ^ filter.render_hash())
}
