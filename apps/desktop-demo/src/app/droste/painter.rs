// A painter with cobalt on raw white glaze. Each stroke lays pigment down:
// thicker at its edges and ends, where the water dries last, and thinner in
// its middle. The fired colour goes from pale blue to near black with how
// much pigment lies at a point.

use cranpose_ui::{ImageBitmap, Point};

use super::{trace::Trace, visit::Hand};

// How far beyond a stroke's edge its softened rim reaches, in pixels.
const RIM: f32 = 0.75;
// How far the looser hand strays from the lines of the drawing, in units.
const ASTRAY: f32 = 2.2;

pub(super) struct Painter {
    // Pixels to a unit of the drawing.
    scale: f32,
    width: usize,
    height: usize,
    // How much pigment lies on each pixel.
    pigment: Vec<f32>,
    // The stroke being laid: how far each pixel lies outside its edge, in
    // pixels, and how far along it.
    reach: Vec<(f32, f32)>,
    strokes: u32,
    hand: Hand,
}

// The pixels a stroke touches, from the first of each pair up to the second.
#[derive(Clone, Copy)]
struct Patch {
    columns: (usize, usize),
    rows: (usize, usize),
}

impl Painter {
    // A sheet `width` by `height` units big, `scale` pixels to a unit.
    pub(super) fn new((width, height): (f32, f32), scale: f32, hand: Hand) -> Self {
        let (width, height) = (pixels(width * scale), pixels(height * scale));
        Self {
            scale,
            width,
            height,
            pigment: vec![0.0; width * height],
            reach: vec![(f32::MAX, 0.0); width * height],
            strokes: match hand {
                Hand::Steady => 0,
                Hand::Loose => 500,
            },
            hand,
        }
    }

    // A brush stroke along `trace`, thin where it starts and thinner where
    // it lifts off.
    pub(super) fn ink(&mut self, trace: &Trace, width: f32) {
        self.stroke(trace, [0.5 * width, width, 0.3 * width], 0.95);
    }

    // A pale stroke, as for things far off.
    pub(super) fn faint(&mut self, trace: &Trace, width: f32) {
        self.stroke(trace, [0.6 * width, width, 0.4 * width], 0.42);
    }

    // A line of about one width, as around a shape.
    pub(super) fn contour(&mut self, trace: &Trace, width: f32) {
        self.stroke(trace, [0.85 * width, width, 0.8 * width], 0.95);
    }

    // A filled shape with a line around it.
    pub(super) fn shape(&mut self, trace: &Trace, width: f32, tone: f32) {
        self.wash(trace, tone);
        self.contour(trace, width);
    }

    // A stroke whose width goes through `widths` from its start through its
    // middle to its end.
    pub(super) fn stroke(&mut self, trace: &Trace, widths: [f32; 3], tone: f32) {
        self.strokes += 1;
        let points = trace.points();
        let length: f32 = points.windows(2).map(|ends| gap(ends[0], ends[1])).sum();
        if length <= 0.0 {
            return;
        }
        let widest = widths.iter().copied().fold(0.0, f32::max) * 0.62;
        let patch = self.patch(points, widest * self.scale + RIM + 1.0);
        let seed = self.strokes;
        let mut before = 0.0;
        for ends in points.windows(2) {
            let step = gap(ends[0], ends[1]);
            let (start, end) = (before / length, (before + step) / length);
            before += step;
            let half =
                |along: f32| 0.5 * self.scale * pressed(widths, along) * wavering(along, seed);
            self.reach_step(ends, (start, end), (half(start), half(end)));
        }
        let lifted = 1.0 + 0.25 * noise(seed as f32 * 7.3, 0.5, 11);
        self.settle(patch, |outside, along, grain| {
            let cover = (0.5 - outside).clamp(0.0, 1.0);
            let rim = 0.35 * smooth(-2.2, -0.2, outside);
            // The brush lets go of more pigment where it stops.
            let pool = 0.35 * smooth(0.72, 1.0, along) + 0.12 * smooth(0.12, 0.0, along);
            cover * tone * lifted * (0.72 + rim + pool + 0.22 * grain)
        });
    }

    // A thin layer over the inside of `trace`, darker along its edge and
    // toward the lower right, away from the light.
    pub(super) fn wash(&mut self, trace: &Trace, tone: f32) {
        self.strokes += 1;
        let points = trace.points();
        let patch = self.patch(points, 2.0);
        self.reach_inside(points, patch);
        let (left, right) = patch.columns;
        let (top, bottom) = patch.rows;
        let spans = (
            1.0 / (right - left).max(1) as f32,
            1.0 / (bottom - top).max(1) as f32,
        );
        let width = self.width;
        let rim = 1.1 * self.scale.max(0.5);
        let scale = self.scale;
        let seed = self.strokes;
        for row in top..bottom {
            for column in left..right {
                let index = row * width + column;
                let (outside, _) = std::mem::replace(&mut self.reach[index], (f32::MAX, 0.0));
                let cover = (0.5 - outside).clamp(0.0, 1.0);
                if cover <= 0.0 {
                    continue;
                }
                let lean = (column - left) as f32 * spans.0 + (row - top) as f32 * spans.1;
                let (x, y) = (column as f32 / scale, row as f32 / scale);
                let cloud = noise(x * 0.16, y * 0.16, seed) + 0.5 * noise(x * 0.5, y * 0.5, seed);
                let edge = (outside / rim).exp();
                self.pigment[index] += cover
                    * tone
                    * (0.5 + 0.42 * (lean - 0.7) + 0.55 * edge + 0.3 * cloud).max(0.08);
            }
        }
    }

    // Wipes the pigment off the inside of `trace`: what is painted next
    // stands in front of what was there.
    pub(super) fn wipe(&mut self, trace: &Trace) {
        let points = trace.points();
        let patch = self.patch(points, 2.0);
        self.reach_inside(points, patch);
        for row in patch.rows.0..patch.rows.1 {
            for column in patch.columns.0..patch.columns.1 {
                let index = row * self.width + column;
                let (outside, _) = std::mem::replace(&mut self.reach[index], (f32::MAX, 0.0));
                self.pigment[index] *= (0.5 + outside).clamp(0.0, 1.0);
            }
        }
    }

    // A drop of paint.
    pub(super) fn dot(&mut self, x: f32, y: f32, radius: f32) {
        let end = 0.2 * radius;
        let trace = super::trace::straight(&[(x - end, y), (x + end, y + 0.5 * end)]);
        self.stroke(&trace, [2.0 * radius; 3], 0.95);
    }

    // The fired painting on clear glaze.
    pub(super) fn fired(&self) -> Option<ImageBitmap> {
        let mut pixels = Vec::with_capacity(self.pigment.len() * 4);
        for &pigment in &self.pigment {
            pixels.extend_from_slice(&cobalt(pigment));
        }
        ImageBitmap::from_rgba8(narrow(self.width), narrow(self.height), pixels).ok()
    }

    fn patch(&self, points: &[Point], margin: f32) -> Patch {
        let mut low = Point::new(f32::MAX, f32::MAX);
        let mut high = Point::new(f32::MIN, f32::MIN);
        for &point in points {
            let point = self.in_pixels(point);
            low = Point::new(low.x.min(point.x), low.y.min(point.y));
            high = Point::new(high.x.max(point.x), high.y.max(point.y));
        }
        let span = |low: f32, high: f32, end: usize| {
            (
                pixels(low - margin).min(end),
                pixels(high + margin + 1.0).min(end),
            )
        };
        Patch {
            columns: span(low.x, high.x, self.width),
            rows: span(low.y, high.y, self.height),
        }
    }

    // Notes, for the pixels around one step of a stroke, how far each lies
    // outside its edge when that is nearer than any step before.
    fn reach_step(&mut self, ends: &[Point], along: (f32, f32), halves: (f32, f32)) {
        let patch = self.patch(ends, halves.0.max(halves.1) + RIM + 1.5);
        let (from, to) = (self.in_pixels(ends[0]), self.in_pixels(ends[1]));
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let squared = (dx * dx + dy * dy).max(1.0e-6);
        for row in patch.rows.0..patch.rows.1 {
            let y = row as f32 + 0.5 - from.y;
            for column in patch.columns.0..patch.columns.1 {
                let x = column as f32 + 0.5 - from.x;
                let share = ((x * dx + y * dy) / squared).clamp(0.0, 1.0);
                let distance = (x - share * dx).hypot(y - share * dy);
                let outside = distance - (halves.0 + (halves.1 - halves.0) * share);
                let known = &mut self.reach[row * self.width + column];
                if outside < known.0 {
                    *known = (outside, along.0 + (along.1 - along.0) * share);
                }
            }
        }
    }

    // Notes how far each pixel of `patch` lies outside the shape through
    // `points`, below zero inside it.
    fn reach_inside(&mut self, points: &[Point], patch: Patch) {
        let corners: Vec<Point> = points.iter().map(|&point| self.in_pixels(point)).collect();
        for row in patch.rows.0..patch.rows.1 {
            let y = row as f32 + 0.5;
            for column in patch.columns.0..patch.columns.1 {
                let x = column as f32 + 0.5;
                let mut inside = false;
                let mut nearest = f32::MAX;
                let mut from = corners[corners.len() - 1];
                for &to in &corners {
                    let (dx, dy) = (to.x - from.x, to.y - from.y);
                    if (from.y > y) != (to.y > y) && x < from.x + (y - from.y) / dy * dx {
                        inside = !inside;
                    }
                    let squared = (dx * dx + dy * dy).max(1.0e-6);
                    let share = (((x - from.x) * dx + (y - from.y) * dy) / squared).clamp(0.0, 1.0);
                    let (ex, ey) = (x - from.x - share * dx, y - from.y - share * dy);
                    nearest = nearest.min(ex * ex + ey * ey);
                    from = to;
                }
                let distance = nearest.sqrt();
                self.reach[row * self.width + column].0 = if inside { -distance } else { distance };
            }
        }
    }

    // Lays the noted stroke down: `laid` tells how much pigment a pixel
    // takes from how far it lies outside the edge, how far along the stroke
    // it lies, and the glaze's grain there.
    fn settle(&mut self, patch: Patch, laid: impl Fn(f32, f32, f32) -> f32) {
        for row in patch.rows.0..patch.rows.1 {
            for column in patch.columns.0..patch.columns.1 {
                let index = row * self.width + column;
                let (outside, along) = std::mem::replace(&mut self.reach[index], (f32::MAX, 0.0));
                if outside < 0.5 {
                    let (x, y) = (column as f32 / self.scale, row as f32 / self.scale);
                    let grain = noise(x * 0.9, y * 0.9, 5);
                    self.pigment[index] += laid(outside, along, grain);
                }
            }
        }
    }

    // Where the brush sets `point` of the drawing.
    fn in_pixels(&self, point: Point) -> Point {
        match self.hand {
            Hand::Steady => Point::new(point.x * self.scale, point.y * self.scale),
            Hand::Loose => {
                let astray = |seed| ASTRAY * noise(point.x * 0.045, point.y * 0.045, seed);
                Point::new(
                    self.width as f32 - (point.x + astray(21)) * self.scale,
                    (point.y + astray(22)) * self.scale,
                )
            }
        }
    }
}

// The colour of `pigment` fired on white: straight alpha.
fn cobalt(pigment: f32) -> [u8; 4] {
    const PALE: [f32; 3] = [98.0, 126.0, 205.0];
    const BLUE: [f32; 3] = [44.0, 66.0, 152.0];
    const DEEP: [f32; 3] = [22.0, 28.0, 82.0];
    if pigment <= 0.0 {
        return [0; 4];
    }
    let alpha = 1.0 - (-1.9 * pigment).exp();
    let (first, second) = (smooth(0.0, 0.7, pigment), smooth(0.6, 1.9, pigment));
    let mut fired = [0; 4];
    for (index, channel) in fired.iter_mut().take(3).enumerate() {
        let light = PALE[index] + (BLUE[index] - PALE[index]) * first;
        *channel = byte(light + (DEEP[index] - light) * second);
    }
    fired[3] = byte(alpha * 255.0);
    fired
}

fn gap(from: Point, to: Point) -> f32 {
    (to.x - from.x).hypot(to.y - from.y)
}

fn pressed(widths: [f32; 3], along: f32) -> f32 {
    let [start, middle, end] = widths;
    let from = if along < 0.5 { start } else { end };
    let away = (2.0 * along - 1.0).abs();
    middle + (from - middle) * away * away
}

// A hand never holds a brush quite still.
fn wavering(along: f32, seed: u32) -> f32 {
    1.0 + 0.2 * noise(along * 9.0, 0.0, seed)
}

pub(super) fn smooth(from: f32, to: f32, value: f32) -> f32 {
    let share = ((value - from) / (to - from)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

// Smooth noise from -1 to 1.
pub(super) fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (across, down) = (ease(x - left), ease(y - top));
    let at = |dx: f32, dy: f32| speck(offset(left + dx), offset(top + dy), seed);
    let upper = at(0.0, 0.0) + (at(1.0, 0.0) - at(0.0, 0.0)) * across;
    let lower = at(0.0, 1.0) + (at(1.0, 1.0) - at(0.0, 1.0)) * across;
    (upper + (lower - upper) * down) * 2.0 - 1.0
}

// A fixed value from 0 to 1 for each whole point.
pub(super) fn speck(x: i32, y: i32, seed: u32) -> f32 {
    let mut mixed = x.cast_unsigned().wrapping_mul(0x9E37_79B1)
        ^ y.cast_unsigned().wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D);
    mixed = (mixed ^ (mixed >> 12)).wrapping_mul(0x297A_2D39);
    ((mixed ^ (mixed >> 15)) & 0xFFFF) as f32 / 65535.0
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a clamped count of pixels"
)]
pub(super) fn pixels(length: f32) -> usize {
    length.clamp(0.0, 8192.0).round() as usize
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a clamped channel"
)]
pub(super) fn byte(value: f32) -> u8 {
    value.round().clamp(0.0, 255.0) as u8
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a sheet has at most 8192 pixels a side"
)]
pub(super) fn narrow(count: usize) -> u32 {
    count as u32
}

// The whole cell a place lies in.
#[expect(clippy::cast_possible_truncation, reason = "a place on a sheet")]
pub(super) fn offset(place: f32) -> i32 {
    place.floor() as i32
}
