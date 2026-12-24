//! A child layer's surface drawn into its parent through the child's
//! transform, and the rounded mask of its clip.

use cranpose_render_common::graph::ProjectiveTransform;
use cranpose_ui_graphics::{Point, Rect, expand_rect};

use super::{CompositeSource, DeviceRect, SurfaceRender};
use crate::{
    collect::{ChildLayer, uniform_scale_translation},
    draw_pass::{ResolvedComposite, ResolvedCompositeKind},
    effect_renderer::{CompositeSampleMode, RoundedCompositeMask},
    scene::LayerRoundedClip,
};

// A transformed child's surface projected through its transform; none
// when the transform cannot be inverted.
pub(super) fn projected_child_composite(
    child: &ChildLayer,
    z: usize,
    source: CompositeSource,
    surface: &SurfaceRender,
    snap: Point,
    scale: f32,
    visible: DeviceRect,
) -> Option<ResolvedComposite> {
    let source_to_parent = surface_to_parent_device(surface, child.transform, snap, scale);
    let inverse = source_to_parent.inverse()?;
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: surface.rect.width,
        height: surface.rect.height,
    };
    let rounded_mask = child.rounded_clip().map(|clip| {
        let mut mask = rounded_mask(clip, Point::default(), surface.scale);
        mask.rect[0] -= surface.rect.x;
        mask.rect[1] -= surface.rect.y;
        mask
    });
    // The clip blends the straight edges too, over the pixels on both sides.
    let dest = source_to_parent.front_polygon(if rounded_mask.is_some() {
        expand_rect(whole, 1.0)
    } else {
        whole
    });
    if dest.is_empty() {
        return None;
    }
    let bounds = dest.bounds();
    Some(ResolvedComposite {
        z_index: z,
        source: source.texture,
        content: source.content,
        dest: DeviceRect::from_rect(bounds).tuple(),
        scissor: Some(visible.tuple()),
        kind: ResolvedCompositeKind::Projective {
            dest,
            inverse: inverse.matrix(),
            alpha: child.alpha,
            blend_mode: child.blend_mode,
            rounded_mask,
            sample_mode: if surface.region.is_some() || surface.flat {
                CompositeSampleMode::Texels
            } else {
                CompositeSampleMode::Linear
            },
            source_region: surface.region.map(DeviceRect::tuple),
        },
    })
}

// The rounded mask of a child whose transform keeps its rounded clip
// axis-aligned, a uniform scale and a translation, with the radii scaled
// as the child is; none under a rotation or a projection, which no
// axis-aligned mask matches.
pub(super) fn grid_rounded_mask(
    child: &ChildLayer,
    snap: Point,
    scale: f32,
) -> Option<RoundedCompositeMask> {
    let clip = child.rounded_clip()?;
    let (uniform, _) = uniform_scale_translation(child.transform)?;
    Some(rounded_mask(
        LayerRoundedClip {
            rect: child
                .transform
                .bounds_for_rect(clip.rect)
                .translate(snap.x, snap.y),
            radii: clip.radii.map(|radius| radius * uniform),
        },
        Point::default(),
        scale,
    ))
}

pub(super) fn rounded_mask(
    clip: LayerRoundedClip,
    snap: Point,
    scale: f32,
) -> RoundedCompositeMask {
    let rect = DeviceRect::from_logical(clip.rect.translate(snap.x, snap.y), scale);
    RoundedCompositeMask {
        rect: [rect.x, rect.y, rect.width, rect.height],
        radii: clip.radii.map(|radius| radius * scale),
    }
}

// Source pixel -> parent device pixel for a projective child surface.
fn surface_to_parent_device(
    surface: &SurfaceRender,
    transform: ProjectiveTransform,
    snap: Point,
    scale: f32,
) -> ProjectiveTransform {
    ProjectiveTransform::translation(surface.rect.x, surface.rect.y)
        .then(ProjectiveTransform::uniform_scale(1.0 / surface.scale))
        .then(transform)
        .then(ProjectiveTransform::translation(snap.x, snap.y))
        .then(ProjectiveTransform::uniform_scale(scale))
}
