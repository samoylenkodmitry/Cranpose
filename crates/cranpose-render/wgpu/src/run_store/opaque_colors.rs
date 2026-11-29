// CPU-side colour preparation for run tables: layer paint applied to gradient
// stops on upload, and 8-bit unorm snapping for plain unstroked solid opaque
// rects shared with `opaque_prefix::page_fill_color` so clears and opaque rect
// draws match across backends without per-vertex shader work or double-quantizing
// anti-aliased thin and curved shapes.

use cranpose_render_common::style_shared::apply_paint_to_color;
use cranpose_ui_graphics::{
    Color, FRAGMENT_KIND_FILL, GradientStopRecord, RECORD_KIND_RECT, ShapeRecordBody,
    record_fragment_kind,
};

use super::PlacementData;
use crate::{
    geometry::snap_opaque_unorm8,
    scene::{PLACEMENT_PAINTED, Placement},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaintKey {
    alpha_bits: u32,
    filter: Option<[u32; 20]>,
}

impl PaintKey {
    pub(super) fn of(placement: &Placement) -> Self {
        Self {
            alpha_bits: placement.alpha.to_bits(),
            filter: placement
                .color_filter
                .as_deref()
                .map(|filter| filter.as_matrix().map(f32::to_bits)),
        }
    }

    pub(super) fn paints(self) -> bool {
        self.alpha_bits != 1.0f32.to_bits() || self.filter.is_some()
    }
}

pub(super) fn painted_stops(
    stops: &[GradientStopRecord],
    placement: &Placement,
    out: &mut Vec<GradientStopRecord>,
) {
    out.clear();
    let filter = placement.color_filter.as_deref();
    out.extend(stops.iter().map(|stop| {
        let color = apply_paint_to_color(
            Color(stop.color[0], stop.color[1], stop.color[2], stop.color[3]),
            placement.alpha,
            filter,
        );
        GradientStopRecord {
            color: [color.0, color.1, color.2, color.3],
            position: stop.position,
        }
    }));
}

fn plain_opaque_rect(body: &ShapeRecordBody) -> bool {
    body.brush == 0
        && body.color[3] >= 1.0
        && record_fragment_kind(body.flags) == FRAGMENT_KIND_FILL
        && (body.flags & 0b11) == RECORD_KIND_RECT
        && body.rect[2] >= 1.0
        && body.rect[3] >= 1.0
}

pub(super) fn prepare_bodies<'a>(
    bodies: &'a [ShapeRecordBody],
    paint: PaintKey,
    scratch: &'a mut Vec<ShapeRecordBody>,
) -> &'a [ShapeRecordBody] {
    if paint.paints() || !bodies.iter().any(plain_opaque_rect) {
        return bodies;
    }
    scratch.clear();
    scratch.extend(bodies.iter().map(|&body| {
        if plain_opaque_rect(&body) {
            ShapeRecordBody {
                color: snap_opaque_unorm8(body.color),
                ..body
            }
        } else {
            body
        }
    }));
    scratch.as_slice()
}

pub(super) fn snap_arena_bodies(bodies: &mut [ShapeRecordBody], placements: &[PlacementData]) {
    for body in bodies {
        if plain_opaque_rect(body)
            && (placements[body.placement as usize].flags & PLACEMENT_PAINTED) == 0
        {
            body.color = snap_opaque_unorm8(body.color);
        }
    }
}
