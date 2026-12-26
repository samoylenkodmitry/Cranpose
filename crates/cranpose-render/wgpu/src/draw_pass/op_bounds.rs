use cranpose_ui_graphics::Rect;

use crate::{
    geometry::snap_delta_for_anchor,
    render::{clipped_bounds, image_draw_bounds, text_draw_bounds},
    rrect_shadow::rrect_shadow_bounds,
    scene::{DrawOp, DrawOpKind, Placement, RunDraw, SolidFillDraw},
    scenes::SceneView,
};

/// The logical rect `op` may draw into: a shape, image or text by its
/// snapped bounds within its clip, an unblurred shadow by the union of its
/// parts. A blurred shadow draws nothing itself (it resolves to a
/// composite).
pub(crate) fn op_draw_bounds(scene: SceneView<'_>, op: DrawOp, root_scale: f32) -> Option<Rect> {
    match op.kind() {
        DrawOpKind::Run(index) => run_draw_bounds(scene.run(index), root_scale),
        DrawOpKind::SolidFill(index) => solid_fill_draw_bounds(scene.solid_fill(index), root_scale),
        DrawOpKind::Image(index) => image_draw_bounds(scene.image(index), root_scale),
        DrawOpKind::Text(index) => text_draw_bounds(scene.text(index), root_scale),
        DrawOpKind::RRectShadow(index) => {
            rrect_shadow_bounds(scene.rrect_shadow(index), root_scale)
        }
        DrawOpKind::RetainedChunk(index) => Some(scene.retained_chunk(index).bounds),
        DrawOpKind::Shadow(index) => shadow_draw_bounds(scene.shadow_draw(index), root_scale),
    }
}

// Out of line: most shadows are round rects or need a surface.
#[inline(never)]
fn shadow_draw_bounds(shadow: &crate::scene::ShadowDraw, root_scale: f32) -> Option<Rect> {
    if shadow.requires_surface() {
        return None;
    }
    shadow_caster_bounds(shadow, root_scale)
        .into_iter()
        .chain(
            shadow
                .texts
                .iter()
                .filter_map(|text| text_draw_bounds(text, root_scale)),
        )
        .reduce(|a, b| a.union(b))
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn run_draw_bounds(run: &RunDraw, root_scale: f32) -> Option<Rect> {
    placed_draw_bounds(run.bounds, &run.placement, root_scale)
}

pub(crate) fn solid_fill_draw_bounds(fill: &SolidFillDraw, root_scale: f32) -> Option<Rect> {
    placed_draw_bounds(fill.bounds(), &fill.placement, root_scale)
}

#[inline]
fn placed_draw_bounds(bounds: Rect, placement: &Placement, root_scale: f32) -> Option<Rect> {
    clipped_bounds(
        placed_snapped_bounds(bounds, placement, root_scale),
        placement.clip(),
    )
}

// The logical rect a placed shape draws into, snapped, before its clip.
pub(super) fn placed_snapped_bounds(bounds: Rect, placement: &Placement, root_scale: f32) -> Rect {
    let snap_delta = placement
        .snap_anchor()
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, root_scale));
    bounds.translate(snap_delta.x, snap_delta.y)
}

/// The snapped bounds of an unblurred shadow's casters, within the
/// shadow's clip.
fn shadow_caster_bounds(shadow: &crate::scene::ShadowDraw, root_scale: f32) -> Option<Rect> {
    shadow
        .shapes
        .as_ref()
        .and_then(|run| run_draw_bounds(run, root_scale))
}

/// Whether `op` draws any pixel inside `viewport_rect`.
pub(crate) fn op_is_visible_in_rect(
    scene: SceneView<'_>,
    op: DrawOp,
    viewport_rect: Rect,
    root_scale: f32,
) -> bool {
    op_draw_bounds(scene, op, root_scale)
        .is_some_and(|bounds| bounds.intersect(viewport_rect).is_some())
}
