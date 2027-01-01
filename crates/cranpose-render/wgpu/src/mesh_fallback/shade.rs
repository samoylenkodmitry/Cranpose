// How a record's points take their colours.

use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, GradientStopRecord, ShapeRecordBody,
};

use super::placement::{MeshPaint, MeshPlacement, MeshRecords, Point};

// How a record colours a point: one colour, already painted, or a gradient
// whose colours the paint then changes.
pub(super) enum Shade<'a> {
    Solid([f32; 4]),
    Gradient {
        kind: u32,
        // Linear: start and end. Radial: centre and radius in `[2]`.
        // Sweep: centre.
        points: [f32; 4],
        stops: &'a [GradientStopRecord],
        paint: Option<&'a MeshPaint>,
    },
}

impl<'a> Shade<'a> {
    pub(super) fn of(
        body: &ShapeRecordBody,
        placement: &'a MeshPlacement,
        tables: MeshRecords<'a>,
    ) -> Self {
        let Some(brush) = body
            .brush
            .checked_sub(1)
            .and_then(|index| tables.brushes.get(index as usize))
        else {
            return Self::Solid(paint(body.color, placement.paint.as_ref()));
        };
        let start = brush.stop_start as usize;
        let stops = tables
            .stops
            .get(start..start + brush.stop_count as usize)
            .unwrap_or_default();
        // The points of a gradient are places. A radial one's third value is
        // its radius.
        let place = |value: f32, axis: usize| {
            placement.snapped((value + placement.offset[axis]) * placement.scale)
        };
        let [first_x, first_y, second_x, second_y] = brush.params;
        let points = if brush.kind == BRUSH_KIND_LINEAR {
            [
                place(first_x, 0),
                place(first_y, 1),
                place(second_x, 0),
                place(second_y, 1),
            ]
        } else {
            [
                place(first_x, 0),
                place(first_y, 1),
                second_x * placement.scale,
                0.0,
            ]
        };
        Self::Gradient {
            kind: brush.kind,
            points,
            stops,
            paint: placement.paint.as_ref(),
        }
    }

    pub(super) fn at(&self, point: Point) -> [f32; 4] {
        match self {
            Self::Solid(color) => *color,
            Self::Gradient {
                kind,
                points,
                stops,
                paint: paints,
            } => {
                let t = match *kind {
                    BRUSH_KIND_LINEAR => {
                        let axis = [points[2] - points[0], points[3] - points[1]];
                        let length = axis[0] * axis[0] + axis[1] * axis[1];
                        if length > 0.0 {
                            ((point[0] - points[0]) * axis[0] + (point[1] - points[1]) * axis[1])
                                / length
                        } else {
                            0.0
                        }
                    }
                    BRUSH_KIND_RADIAL => {
                        let distance = (point[0] - points[0]).hypot(point[1] - points[1]);
                        if points[2] > 0.0 {
                            distance / points[2]
                        } else {
                            0.0
                        }
                    }
                    BRUSH_KIND_SWEEP => {
                        let angle = (point[1] - points[1]).atan2(point[0] - points[0]);
                        angle.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
                    }
                    _ => 0.0,
                };
                paint(stop_color(stops, t), *paints)
            }
        }
    }
}

// The stops' colour at `t`, clamped to the first and last.
fn stop_color(stops: &[GradientStopRecord], t: f32) -> [f32; 4] {
    let Some(first) = stops.first() else {
        return [0.0; 4];
    };
    let t = t.clamp(0.0, 1.0);
    if t <= first.position[0] {
        return first.color;
    }
    for pair in stops.windows(2) {
        let (from, to) = (&pair[0], &pair[1]);
        if t <= to.position[0] {
            let span = to.position[0] - from.position[0];
            let along = if span > 0.0 {
                (t - from.position[0]) / span
            } else {
                1.0
            };
            return std::array::from_fn(|channel| {
                from.color[channel] + (to.color[channel] - from.color[channel]) * along
            });
        }
    }
    stops.last().map_or([0.0; 4], |last| last.color)
}

// The colour `color` paints under `paint`: quantized to 8 bits, faded by
// the layer alpha and filtered, as the shape stage paints it.
fn paint(color: [f32; 4], paint: Option<&MeshPaint>) -> [f32; 4] {
    let Some(paint) = paint else {
        return color;
    };
    let mut painted = color.map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5).floor() / 255.0);
    painted[3] = (painted[3] * paint.alpha).clamp(0.0, 1.0);
    if let Some((matrix, offset)) = paint.filter {
        let input = painted;
        painted = std::array::from_fn(|row| {
            let filtered: f32 = (0..4)
                .map(|column| matrix[column][row] * input[column])
                .sum();
            (filtered + offset[row]).clamp(0.0, 1.0)
        });
    }
    painted
}
