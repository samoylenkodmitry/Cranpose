//! A child layer's surface drawn into its parent through the child's
//! transform, and the rounded mask of its clip.

use cranpose_render_common::graph::ProjectiveTransform;
use cranpose_ui_graphics::{Point, Rect};

use super::{CompositeSource, DeviceRect, SurfaceRender};
use crate::{
    collect::{ChildLayer, uniform_scale_translation},
    draw_pass::{ResolvedComposite, ResolvedCompositeKind},
    effect_renderer::{CompositeSampleMode, RoundedCompositeMask},
    scene::LayerRoundedClip,
};

// The pixels of a surface that one pixel of the target takes across each edge of
// the surface, where that edge lies farthest from the eye.
struct EdgeSteps {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl EdgeSteps {
    fn of(surface: Rect, to_target: &ProjectiveTransform, inverse: &ProjectiveTransform) -> Self {
        let [_, _, away] = to_target.matrix();
        let [across, down, back] = inverse.matrix();
        let (right, bottom) = (surface.width, surface.height);
        let distance = |x: f32, y: f32| (away[0] * x + away[1] * y + away[2]).max(0.0);
        let step = |row: [f32; 3], at: f32, ends: [f32; 2]| {
            (row[0] - at * back[0]).hypot(row[1] - at * back[1]) * ends[0].max(ends[1])
        };
        let corners = [
            distance(0.0, 0.0),
            distance(right, 0.0),
            distance(right, bottom),
            distance(0.0, bottom),
        ];
        Self {
            left: step(across, 0.0, [corners[0], corners[3]]),
            top: step(down, 0.0, [corners[0], corners[1]]),
            right: step(across, right, [corners[1], corners[2]]),
            bottom: step(down, bottom, [corners[2], corners[3]]),
        }
    }

    fn half_a_pixel_around(&self, surface: Rect) -> Rect {
        Rect {
            x: surface.x - 0.5 * self.left,
            y: surface.y - 0.5 * self.top,
            width: surface.width + 0.5 * (self.left + self.right),
            height: surface.height + 0.5 * (self.top + self.bottom),
        }
    }

    // The alpha of a clip of `width` by `height` that covers less than a pixel
    // of the target across or down, where the blends of its two edges overlap:
    // it shows as much ink as it has area.
    fn thinned(&self, width: f32, height: f32) -> f32 {
        let part = |size: f32, step: f32| {
            let pixels = (size / step.max(f32::MIN_POSITIVE)).min(1.0);
            4.0 * pixels / ((1.0 + pixels) * (1.0 + pixels))
        };
        part(width, self.left.max(self.right)) * part(height, self.top.max(self.bottom))
    }
}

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
    // The clip blends the straight edges too, over half a pixel of the target
    // on both sides.
    let (drawn, thinned) = match &rounded_mask {
        Some(mask) => {
            let steps = EdgeSteps::of(whole, &source_to_parent, &inverse);
            let [_, _, width, height] = mask.rect;
            (
                steps.half_a_pixel_around(whole),
                steps.thinned(width, height),
            )
        }
        None => (whole, 1.0),
    };
    let dest = source_to_parent.front_polygon(drawn);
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
            alpha: child.alpha * thinned,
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
