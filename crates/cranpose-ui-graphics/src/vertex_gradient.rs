use crate::{BRUSH_KIND_LINEAR, BrushRecord, GradientStopRecord, TileMode};

const MIN_STOP_SPAN: f32 = 0.00001;
const MIN_SQUARED_LENGTH: f32 = 1.0;

/// A linear gradient between two stops: its start, its direction and squared
/// length, and the stops' positions. `None` for any other brush or a
/// degenerate one.
struct TwoStopLine {
    start: (f32, f32),
    direction: (f32, f32),
    length: f32,
    stops: (f32, f32),
}

fn two_stop_line(brush: &BrushRecord, stops: &[GradientStopRecord]) -> Option<TwoStopLine> {
    let start = brush.stop_start as usize;
    let (first, last) = (stops.get(start)?, stops.get(start + 1)?);
    if brush.kind != BRUSH_KIND_LINEAR || brush.stop_count != 2 {
        return None;
    }
    let [start_x, start_y, end_x, end_y] = brush.params;
    let (dx, dy) = (end_x - start_x, end_y - start_y);
    let line = TwoStopLine {
        start: (start_x, start_y),
        direction: (dx, dy),
        length: dx * dx + dy * dy,
        stops: (first.position[0], last.position[0]),
    };
    (line.stops.1 - line.stops.0 >= MIN_STOP_SPAN && line.length >= MIN_SQUARED_LENGTH)
        .then_some(line)
}

pub(crate) fn spans_quad(
    brush: &BrushRecord,
    stops: &[GradientStopRecord],
    rect: [f32; 4],
) -> bool {
    let [left, top, width, height] = rect;
    let (right, bottom) = (left + width, top + height);
    let Some(line) = two_stop_line(brush, stops).filter(|_| continuous(brush.tile_mode)) else {
        return false;
    };
    let (band_start, band_end) = (line.stops.0.max(0.0), line.stops.1.min(1.0));
    [(left, top), (right, top), (left, bottom), (right, bottom)]
        .into_iter()
        .all(|(x, y)| {
            let t = ((x - line.start.0) * line.direction.0 + (y - line.start.1) * line.direction.1)
                / line.length;
            t >= band_start && t <= band_end
        })
}

/// Whether a slice of a path fill may take `brush` from its vertices: a
/// clamped linear gradient between two stops within `0..=1`. Clamping where
/// the slice lies between the stops then gives exactly the colour the
/// gradient sampler gives.
pub(crate) fn clamps_between_two_stops(brush: &BrushRecord, stops: &[GradientStopRecord]) -> bool {
    brush.tile_mode == TileMode::Clamp as u32
        && two_stop_line(brush, stops)
            .is_some_and(|line| line.stops.0 >= 0.0 && line.stops.1 <= 1.0)
}

fn continuous(tile_mode: u32) -> bool {
    tile_mode == TileMode::Clamp as u32 || tile_mode == TileMode::Mirror as u32
}

#[cfg(test)]
#[path = "tests/vertex_gradient_tests.rs"]
mod tests;
