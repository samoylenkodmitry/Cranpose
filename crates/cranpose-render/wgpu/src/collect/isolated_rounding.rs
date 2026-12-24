// How the rounded clip of a layer on a surface of its own, or drawn in place
// under its transform, cuts what the layer draws.

use cranpose_render_common::graph::ProjectiveTransform;

use super::{
    CornerCut, RasterScale, Visit, corner_cut, rounded_clip_for_layer, uniform_scale_translation,
};
use crate::scene::ClipRounding;

// The rounding that the shapes of the layer of `visit` take, or else the corner
// radii of the mask that its surface composites through. A mask lies along the
// axes of the target, so where `transform` turns, mirrors or skews the layer
// the shapes round themselves in the layer's own space when they all can.
pub(super) fn isolated_rounding(
    visit: &Visit<'_>,
    transform: ProjectiveTransform,
    raster_scale: RasterScale,
) -> (Option<ClipRounding>, Option<[f32; 4]>) {
    let Some(clip) = rounded_clip_for_layer(visit.layer, visit.graphics) else {
        return (None, None);
    };
    // An effect draws past what its layer clips, and a glass takes the mask
    // itself.
    let masked = uniform_scale_translation(transform).is_some()
        || visit.graphics.render_effect.is_some()
        || visit.graphics.backdrop_effect.is_some()
        || visit.graphics.space.is_some();
    if masked {
        return (None, Some(clip.radii));
    }
    match corner_cut(visit.layer, clip, raster_scale) {
        CornerCut::Nothing => (None, None),
        CornerCut::Shapes(radius) => (
            Some(ClipRounding {
                rect: clip.rect,
                radius,
            }),
            None,
        ),
        CornerCut::Mask => (None, Some(clip.radii)),
    }
}

// The key of the pixels that content of `content_hash` draws through
// `rounding`.
pub(super) fn rounded_content_key(content_hash: u64, rounding: Option<ClipRounding>) -> u64 {
    match rounding {
        Some(rounding) => {
            content_hash ^ u64::from(rounding.radius.to_bits()).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        }
        None => content_hash,
    }
}
