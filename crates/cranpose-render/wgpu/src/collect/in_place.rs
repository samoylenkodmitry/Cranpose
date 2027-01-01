// Transform checks deciding when an isolated layer keeps exact in-place
// geometry and pixel parity inside its parent's pass.

use cranpose_render_common::graph::ProjectiveTransform;
use cranpose_ui_graphics::{BlendMode, Rect};

use super::{AFFINE_TOLERANCE, Visit, similarity_scale};
use crate::{scene::RunDraw, scenes::SceneView};

// The scale a layer whose transform scales by `scale` draws its content at
// in place, against its parent's, for a layer rasterized at `raster_scale`:
// one that keeps content's size draws it at the parent's scale, and one
// that scales at the scale its surface would raster. `None` while its scale
// moves within a raster it holds, which it keeps compositing.
pub(crate) fn in_place_content_scale(scale: f32, raster_scale: f32) -> Option<f32> {
    if (scale - 1.0).abs() <= AFFINE_TOLERANCE {
        Some(1.0)
    } else {
        ((scale - raster_scale).abs() <= AFFINE_TOLERANCE).then_some(raster_scale)
    }
}

// Whether an isolated layer can draw its content straight into its parent's
// pass: its transform only scales evenly at its raster scale, turns and
// moves it, no mask or anything else about it needs a surface, and its
// content draws the same under a transform.
pub(super) fn can_draw_in_place<'a>(
    visit: &Visit<'_>,
    transform: ProjectiveTransform,
    (raster_scale, masked): (f32, bool),
    content: impl FnOnce() -> SceneView<'a>,
) -> bool {
    similarity_scale(transform)
        .and_then(|scale| in_place_content_scale(scale, raster_scale))
        .is_some()
        && !visit.layer.needs_surface_with(visit.graphics)
        && visit.graphics.backdrop_effect.is_none()
        && !masked
        && content_draws_in_place(content())
}

// Whether every part of a layer's content draws the same straight into a
// transformed pass as into a surface of its own: no backdrop, effect range
// or shadow that resolves into a texture, nothing that blends other than
// source-over (it would reach the pixels beneath the layer), no image (its
// quad's edges are not anti-aliased, where a turned surface filters them),
// shadow texts and elevation shadows their clips leave whole (a clip turned
// off the pixel grid is no scissor; a text's own glyphs are cut to its clip
// before the turn), no rounding a clip cuts into (only a scissor cuts it),
// and children that draw in place unclipped.
fn content_draws_in_place(content: SceneView<'_>) -> bool {
    let whole =
        |rect: Rect, clip: Option<Rect>| clip.is_none_or(|clip| clip.intersect(rect) == Some(rect));
    let run_draws_alike = |run: &RunDraw| {
        !run.placement.rounding_cut()
            && run
                .segment_records()
                .all(|segment| segment.blend == BlendMode::SrcOver)
    };
    content.backdrop_layers().is_empty()
        && content.effect_layers().is_empty()
        && content
            .solid_fills()
            .iter()
            .all(|fill| !fill.placement.rounding_cut())
        && content.runs().iter().all(run_draws_alike)
        && content.shadow_draws().iter().all(|shadow| {
            !shadow.requires_surface()
                && shadow
                    .texts
                    .iter()
                    .all(|text| whole(text.rect, text.clip()))
        })
        && content
            .rrect_shadows()
            .iter()
            .all(|shadow| whole(shadow.shadow.covered(), shadow.clip))
        && content.images().is_empty()
        && content
            .children()
            .iter()
            .all(|child| child.in_place && child.clip.is_none())
}
