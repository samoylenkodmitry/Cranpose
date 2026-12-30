use cranpose_ui_graphics::Rect;

use crate::{
    geometry::SnapScale,
    render::{clipped_bounds, image_draw_bounds, text_draw_bounds},
    rrect_shadow::rrect_shadow_bounds,
    scene::{DrawOp, DrawOpKind, Placement, RunDraw, SolidFillDraw, TextDraw},
    scenes::SceneView,
};

pub(super) const EMPTY_BOX: [f32; 4] = [
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];

#[inline]
pub(super) fn boxes_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    (a[0] < b[2]) & (a[2] > b[0]) & (a[1] < b[3]) & (a[3] > b[1])
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn rect_box(rect: Rect) -> [f32; 4] {
    let x1 = rect.x + rect.width;
    let y1 = rect.y + rect.height;
    if x1 > rect.x && y1 > rect.y {
        [rect.x, rect.y, x1, y1]
    } else if x1.is_nan() || y1.is_nan() {
        rect_box_non_finite(rect, x1, y1)
    } else {
        EMPTY_BOX
    }
}

// Preserves `Rect::intersect` behavior for non-finite rects such as
// `(NEG_INFINITY, INFINITY)` (whose `x + width` is `NaN`), keeping them
// visible against finite viewports without letting `NaN` enter chunk unions.
#[cold]
#[inline(never)]
fn rect_box_non_finite(rect: Rect, x1: f32, y1: f32) -> [f32; 4] {
    let axis = |origin: f32, end: f32| {
        if end > origin {
            Some((origin, end))
        } else if end.is_nan() {
            let start = if origin.is_nan() {
                f32::NEG_INFINITY
            } else {
                origin
            };
            Some((start, f32::INFINITY))
        } else {
            None
        }
    };
    match (axis(rect.x, x1), axis(rect.y, y1)) {
        (Some((x0, x1)), Some((y0, y1))) => [x0, y0, x1, y1],
        _ => EMPTY_BOX,
    }
}

#[inline]
pub(super) fn rect_array(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

#[inline]
pub(super) fn rect_from_array(rect: [f32; 4]) -> Rect {
    Rect {
        x: rect[0],
        y: rect[1],
        width: rect[2],
        height: rect[3],
    }
}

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

// Computes both the culling box (`[x0, y0, x1, y1]`, or `EMPTY_BOX` when
// invisible) and the precomputed item rect (`[x, y, width, height]`) that
// `WindowCut` carries to pass prep so cut passes never re-snap or re-clip
// text and shape geometry.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn op_cut_bounds(
    scene: SceneView<'_>,
    op: DrawOp,
    snap: SnapScale,
) -> ([f32; 4], [f32; 4]) {
    match op.kind() {
        DrawOpKind::Run(index) => run_draw_bounds_scaled(scene.run(index), snap)
            .map_or((EMPTY_BOX, [0.0; 4]), |bounds| {
                (rect_box(bounds), rect_array(bounds))
            }),
        DrawOpKind::SolidFill(index) => {
            solid_fill_draw_bounds_scaled(scene.solid_fill(index), snap)
                .map_or((EMPTY_BOX, [0.0; 4]), |bounds| {
                    (rect_box(bounds), rect_array(bounds))
                })
        }
        DrawOpKind::Text(index) => {
            let text = scene.text(index);
            let Some((logical, _)) = text.logical_geometry(snap) else {
                return (EMPTY_BOX, [0.0; 4]);
            };
            (text.reach_box(logical), rect_array(logical))
        }
        _ => (
            op_draw_bounds(scene, op, snap.raw()).map_or(EMPTY_BOX, rect_box),
            [0.0; 4],
        ),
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

#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn run_draw_bounds(run: &RunDraw, root_scale: f32) -> Option<Rect> {
    placed_draw_bounds_scaled(run.bounds, &run.placement, SnapScale::of(root_scale))
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn solid_fill_draw_bounds(fill: &SolidFillDraw, root_scale: f32) -> Option<Rect> {
    placed_draw_bounds_scaled(fill.bounds(), &fill.placement, SnapScale::of(root_scale))
}

#[inline]
pub(super) fn run_draw_bounds_scaled(run: &RunDraw, snap: SnapScale) -> Option<Rect> {
    placed_draw_bounds_scaled(run.bounds, &run.placement, snap)
}

#[inline]
pub(super) fn solid_fill_draw_bounds_scaled(fill: &SolidFillDraw, snap: SnapScale) -> Option<Rect> {
    placed_draw_bounds_scaled(fill.bounds(), &fill.placement, snap)
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(crate) fn text_draw_geometry_in_box(
    text: &TextDraw,
    viewport_box: [f32; 4],
    snap: SnapScale,
) -> Option<(Rect, f32)> {
    text.logical_geometry(snap)
        .filter(|&(logical, _)| boxes_overlap(text.reach_box(logical), viewport_box))
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn placed_draw_bounds_scaled(bounds: Rect, placement: &Placement, snap: SnapScale) -> Option<Rect> {
    let snapped = if placement.has_snap_anchor() {
        let delta = snap.delta(placement.snap_origin());
        bounds.translate(delta.x, delta.y)
    } else {
        bounds
    };
    clipped_bounds(snapped, placement.clip())
}

// The logical rect a placed shape draws into, snapped, before its clip.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn placed_snapped_bounds(bounds: Rect, placement: &Placement, root_scale: f32) -> Rect {
    if placement.has_snap_anchor() {
        let delta = SnapScale::of(root_scale).delta(placement.snap_origin());
        bounds.translate(delta.x, delta.y)
    } else {
        bounds
    }
}

/// The snapped bounds of an unblurred shadow's casters, within the
/// shadow's clip.
fn shadow_caster_bounds(shadow: &crate::scene::ShadowDraw, root_scale: f32) -> Option<Rect> {
    shadow
        .shapes
        .as_ref()
        .and_then(|run| run_draw_bounds(run, root_scale))
}
