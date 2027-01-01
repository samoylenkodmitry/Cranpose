// The outlines of rounded rects.

use super::{placement::Point, strips::Corner};

// The steps of the finest corner arc.
const MOST_STEPS: usize = 12;

// The steps each corner's arc takes: enough that the chords of the
// largest stay within about a tenth of a pixel of its circle, and none at
// a sharp corner, which every ring of a record keeps sharp, so the rings
// keep as many points as each other.
pub(super) fn corner_steps(radii: &[f32; 4]) -> [usize; 4] {
    let largest = radii.iter().copied().fold(0.0f32, f32::max);
    let segments = ((largest.sqrt() * 1.2).ceil() as usize).clamp(1, MOST_STEPS);
    radii.map(|radius| if radius > 0.0 { segments } else { 0 })
}

// The unit vectors of a rounded rect's corner arcs, for each count of steps
// an arc takes, from none to the most: a frame lays thousands of corners.
// Empty until a record needs one.
#[derive(Default)]
pub(super) struct CornerArcs {
    // Each outline reads one whole arc before it starts the next corner.
    units: Vec<Point>,
}

// Where each corner's arc begins, clockwise from the top-left corner.
const ARC_STARTS: [f32; 4] = [
    std::f32::consts::PI,
    1.5 * std::f32::consts::PI,
    0.0,
    0.5 * std::f32::consts::PI,
];

impl CornerArcs {
    fn of(&mut self, steps: usize, corner: usize) -> &[Point] {
        if self.units.is_empty() {
            self.build();
        }
        // Four arcs of each shorter length precede this set of corners.
        let first = (2 * steps + corner) * (steps + 1);
        &self.units[first..=first + steps]
    }

    #[cold]
    fn build(&mut self) {
        self.units
            .reserve_exact(2 * (MOST_STEPS + 1) * (MOST_STEPS + 2));
        for steps in 0..=MOST_STEPS {
            for start in ARC_STARTS {
                self.units.extend((0..=steps).map(|step| {
                    let turned = std::f32::consts::FRAC_PI_2 * step as f32;
                    let angle = start + turned / steps.max(1) as f32;
                    [angle.cos(), angle.sin()]
                }));
            }
        }
    }
}

// A rounded rect: its rect (x, y, width, height), the radii of its corners
// (top-left, top-right, bottom-right, bottom-left) and the steps of each
// corner's arc.
#[derive(Clone, Copy)]
pub(super) struct RoundedRect {
    pub(super) rect: [f32; 4],
    pub(super) radii: [f32; 4],
    pub(super) steps: [usize; 4],
}

impl RoundedRect {
    // Appends to `ring` the outline moved out by `grow` (in when negative), each
    // corner `like` the one given, clockwise from the top-left corner's start, each corner in
    // its steps: one point where it has none.
    pub(super) fn outline(
        &self,
        grow: f32,
        like: Corner,
        arcs: &mut CornerArcs,
        ring: &mut Vec<Corner>,
    ) {
        let Self { rect, radii, steps } = self;
        let left = rect[0] - grow;
        let top = rect[1] - grow;
        let right = (rect[0] + rect[2] + grow).max(left);
        let bottom = (rect[1] + rect[3] + grow).max(top);
        let limit = ((right - left).min(bottom - top) * 0.5).max(0.0);
        for corner in 0..4 {
            let (x, x_in) = if matches!(corner, 0 | 3) {
                (left, 1.0f32)
            } else {
                (right, -1.0)
            };
            let (y, y_in) = if corner < 2 {
                (top, 1.0f32)
            } else {
                (bottom, -1.0)
            };
            let radius = if radii[corner] > 0.0 {
                (radii[corner] + grow).clamp(0.0, limit)
            } else {
                0.0
            };
            let center = [x + x_in * radius, y + y_in * radius];
            ring.extend(
                arcs.of(steps[corner], corner)
                    .iter()
                    .map(|&[cos, sin]| Corner {
                        at: [center[0] + cos * radius, center[1] + sin * radius],
                        ..like
                    }),
            );
        }
    }
}
