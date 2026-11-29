// Layer paint (alpha and colour filter) applied to gradient stops on upload.

use cranpose_render_common::style_shared::apply_paint_to_color;
use cranpose_ui_graphics::{Color, GradientStopRecord};

use crate::scene::Placement;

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
