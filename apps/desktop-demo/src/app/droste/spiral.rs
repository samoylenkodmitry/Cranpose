// How the wall's copies lie on the window. The picture in the frame is the
// wall one step smaller about the wall's focus, so on a map of the wall by
// the logarithm of the distance from the focus and by the angle around it,
// the copies stand one step apart. Turning and stretching that map until a
// walk around the focus also goes some whole steps inward winds the nested
// copies into a spiral that joins itself. On the window every copy is then
// the one around it, turned and scaled about the middle.

use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

use cranpose_ui::{
    space::{Mat4, Mesh, TextureEdges, Vec3},
    Point, Rect, Size,
};

use super::plan::{WallPlan, STEP};

// The most a wall winds: two copies deeper for each walk around.
pub(super) const MOST_WIND: f32 = 2.0;
// How far a ring reaches past its two ends, in radians: its own other end
// covers it, so no gap shows where two edges meet.
const END_REACH: f32 = 0.004;
// The most cells a sheet over a part of the wall takes along a side.
const MOST_CELLS: u16 = 64;

// A point of a plane whose lengths multiply and whose turns add.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Turning {
    // The logarithm of the scale.
    grow: f32,
    // In radians.
    turn: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spiral {
    // The wall's points to one point of the window.
    density: f32,
    wall: Size,
    // The wall's focus, in window points.
    focus: Point,
    // Where the copies shrink to on the window.
    centre: Point,
    // The logarithm of the distance from the focus that keeps its size at
    // any winding.
    level: f32,
    // The turn of the map: how much a walk around the focus goes inward.
    slant: f32,
}

impl Spiral {
    pub(super) fn new(plan: &WallPlan, window: Size, wind: f32) -> Self {
        let density = plan.size.width / window.width;
        let focus = plan.focus();
        let focus = Point::new(focus.x / density, focus.y / density);
        let u = plan.u / density;
        Self {
            density,
            wall: plan.size,
            focus,
            centre: Point::new(focus.x, focus.y + 3.6 * u * wind.clamp(0.0, 1.0)),
            level: (26.0 * u).ln(),
            slant: wind * STEP.ln() / TAU,
        }
    }

    pub(super) fn centre(&self) -> Point {
        self.centre
    }

    // How the copies lie `steps` further in than they stand at rest: turned
    // and scaled about the centre.
    fn stepped(&self, steps: f32) -> Turning {
        let along = steps * STEP.ln() / (1.0 + self.slant * self.slant);
        Turning {
            grow: along,
            turn: self.slant * along,
        }
    }

    // Puts what lies around the centre on the window after a fall of
    // `steps`.
    pub(super) fn fall(&self, steps: f32) -> Mat4 {
        let Turning { grow, turn } = self.stepped(steps);
        let scale = grow.exp();
        Mat4::scaling(Vec3::new(scale, scale, 1.0))
            .then(&Mat4::rotation_z(turn))
            .then(&Mat4::translation(Vec3::new(
                self.centre.x,
                self.centre.y,
                0.0,
            )))
    }

    // Puts the copy `inward` steps deeper than the first around the centre,
    // a little nearer to the viewer than the one around it.
    pub(super) fn copy(&self, inward: i32) -> Mat4 {
        let Turning { grow, turn } = self.stepped(-inward as f32);
        let scale = grow.exp();
        Mat4::scaling(Vec3::new(scale, scale, 1.0))
            .then(&Mat4::rotation_z(turn))
            .then(&Mat4::translation(Vec3::new(
                0.0,
                0.0,
                -0.1 * inward as f32,
            )))
    }

    // Where a point around the focus lies from the centre in the first copy
    // at rest, and the logarithm of how far.
    fn wound(&self, Around { angle, log }: Around) -> (Point, f32) {
        let stretch = 1.0 / (1.0 + self.slant * self.slant);
        let away = log - self.level;
        let reach = self.level + (away - self.slant * angle) * stretch;
        let (sin, cos) = ((angle + self.slant * away) * stretch).sin_cos();
        let distance = reach.exp();
        (Point::new(distance * cos, distance * sin), reach)
    }

    // How a point of a copy moves on the window for each point that `at`
    // moves right on the wall, when `at` shows at `shown`.
    pub(super) fn step_right(&self, at: Point, shown: Point) -> Point {
        let (wx, wy) = (
            at.x / self.density - self.focus.x,
            at.y / self.density - self.focus.y,
        );
        let (zx, zy) = (shown.x - self.centre.x, shown.y - self.centre.y);
        // shown / ((1 - i slant) * at)
        let (dx, dy) = (wx + self.slant * wy, wy - self.slant * wx);
        let squared = (dx * dx + dy * dy).max(1.0e-6) * self.density;
        Point::new((zx * dx + zy * dy) / squared, (zy * dx - zx * dy) / squared)
    }

    // The line on the window where the wall's two ends meet: from `inner`
    // to `outer` points from the centre, after a fall of any length.
    pub(super) fn cut(self, inner: f32, outer: f32) -> impl Iterator<Item = Point> {
        const STEPS: u8 = 48;
        let (from, to) = (inner.ln(), outer.ln());
        (0..=STEPS).map(move |step| {
            let log = from + (to - from) * f32::from(step) / f32::from(STEPS);
            let angle = PI + self.slant * (log - self.level);
            let (sin, cos) = angle.sin_cos();
            Point::new(
                self.centre.x + log.exp() * cos,
                self.centre.y + log.exp() * sin,
            )
        })
    }
}

// A point of the wall by its angle around the focus and the logarithm of its
// distance from it in window points.
#[derive(Clone, Copy)]
struct Around {
    angle: f32,
    log: f32,
}

// A part of the wall as a grid that winds with it. Each vertex's normal
// leans by its share of a walk around the focus, from -0.5 to 0.5, which the
// shader reads the light of the copy's depth from.
pub(super) struct Sheet {
    mesh: Arc<Mesh>,
    // Where each vertex lies on the wall.
    places: Arc<[Around]>,
    // The nearest and the farthest any point of the first copy at rest lies
    // from the centre, as logarithms.
    extent: (f32, f32),
}

impl Sheet {
    // The wall without the picture in its frame: a grid of `around` angles
    // or a few more by `across` distances, which goes on for `under` steps
    // under the copy inside it.
    pub(super) fn ring(spiral: &Spiral, (around, across): (u16, u16), under: f32) -> Self {
        let angles = angles(spiral, around);
        let (edge_right, edge_bottom) = (
            spiral.wall.width / spiral.density - spiral.focus.x,
            spiral.wall.height / spiral.density - spiral.focus.y,
        );
        let mut places = Vec::with_capacity(angles.len() * (usize::from(across) + 2));
        let mut uvs = Vec::with_capacity(places.capacity());
        for row in 0..=across + 1 {
            let steps = if row > across {
                1.0 + under
            } else {
                f32::from(row) / f32::from(across)
            };
            for &angle in &angles {
                let (sin, cos) = angle.sin_cos();
                let sideways = if cos > 0.0 {
                    edge_right
                } else {
                    -spiral.focus.x
                } / cos;
                let upright = if sin > 0.0 {
                    edge_bottom
                } else {
                    -spiral.focus.y
                } / sin;
                let edge = sideways.min(if upright.is_finite() {
                    upright
                } else {
                    f32::MAX
                });
                let distance = edge * STEP.powf(-steps);
                places.push(Around {
                    angle,
                    log: distance.ln(),
                });
                uvs.push([
                    (spiral.focus.x + distance * cos) * spiral.density / spiral.wall.width,
                    (spiral.focus.y + distance * sin) * spiral.density / spiral.wall.height,
                ]);
            }
        }
        let indices = grid(angles.len(), usize::from(across) + 2);
        Self::new(spiral, (places, uvs), indices, TextureEdges::Outline)
    }

    // The part `place` of the wall in cells up to `cell` points of the wall
    // wide, which shows the part `shown` of its content.
    pub(super) fn over(
        spiral: &Spiral,
        place: Rect,
        cell: f32,
        (shown, edges): (Rect, TextureEdges),
    ) -> Self {
        let cells = |length: f32| {
            (1..MOST_CELLS)
                .find(|count| f32::from(*count) * cell >= length)
                .unwrap_or(MOST_CELLS)
        };
        let (across, down) = (cells(place.width), cells(place.height));
        let share = |at: u16, count: u16| f32::from(at) / f32::from(count);
        let count = (usize::from(across) + 1) * (usize::from(down) + 1);
        let mut places = Vec::with_capacity(count);
        let mut uvs = Vec::with_capacity(count);
        for row in 0..=down {
            for column in 0..=across {
                let (right, under) = (share(column, across), share(row, down));
                let (x, y) = (
                    (place.x + place.width * right) / spiral.density - spiral.focus.x,
                    (place.y + place.height * under) / spiral.density - spiral.focus.y,
                );
                places.push(Around {
                    angle: y.atan2(x),
                    log: x.hypot(y).ln(),
                });
                uvs.push([
                    shown.x + shown.width * right,
                    shown.y + shown.height * under,
                ]);
            }
        }
        let indices = grid(usize::from(across) + 1, usize::from(down) + 1);
        Self::new(spiral, (places, uvs), indices, edges)
    }

    fn new(
        spiral: &Spiral,
        (places, uvs): (Vec<Around>, Vec<[f32; 2]>),
        indices: Vec<u32>,
        edges: TextureEdges,
    ) -> Self {
        let (positions, normals, extent) = placed(spiral, &places);
        let mesh = Mesh::new(positions, uvs, Some(normals), indices)
            .unwrap_or_else(|_| Mesh::plane())
            .with_texture_edges(edges);
        Self {
            mesh: Arc::new(mesh),
            places: places.into(),
            extent,
        }
    }

    // The same grid wound as `spiral` winds.
    pub(super) fn rewound(&self, spiral: &Spiral) -> Self {
        let (positions, normals, extent) = placed(spiral, &self.places);
        let mesh = self
            .mesh
            .with_vertices(positions, Some(normals))
            .map_or_else(|_| Arc::clone(&self.mesh), Arc::new);
        Self {
            mesh,
            places: Arc::clone(&self.places),
            extent,
        }
    }

    pub(super) fn mesh(&self) -> Arc<Mesh> {
        Arc::clone(&self.mesh)
    }

    // The copies that show on a window whose corners lie up to `reach` from
    // the centre, over a fall of one step: how many steps inward the first
    // of them stands, and the last, which is `least` points big.
    pub(super) fn shown(&self, spiral: &Spiral, reach: f32, least: f32) -> (i32, i32) {
        let step = spiral.stepped(1.0).grow;
        let first = (self.extent.0 - reach.ln()) / step;
        let last = (self.extent.1 - least.ln()) / step + 1.0;
        (whole(first.ceil()), whole(last.floor()))
    }
}

#[expect(clippy::cast_possible_truncation, reason = "a few dozen steps at most")]
fn whole(steps: f32) -> i32 {
    steps as i32
}

// The grid's angles: even steps, with one more at each corner of the wall,
// so the wall's straight edges stay straight.
fn angles(spiral: &Spiral, around: u16) -> Vec<f32> {
    let (left, top) = (-spiral.focus.x, -spiral.focus.y);
    let (right, bottom) = (
        spiral.wall.width / spiral.density + left,
        spiral.wall.height / spiral.density + top,
    );
    let corners = [
        -PI - END_REACH,
        top.atan2(left),
        top.atan2(right),
        bottom.atan2(right),
        bottom.atan2(left),
        PI + END_REACH,
    ];
    let mut angles = Vec::with_capacity(usize::from(around) + corners.len());
    for ends in corners.windows(2) {
        let (from, to) = (ends[0], ends[1]);
        let count = ((to - from) / TAU * f32::from(around)).ceil().max(1.0);
        let mut step = 0.0;
        while step < count {
            angles.push(from + (to - from) * step / count);
            step += 1.0;
        }
    }
    angles.push(PI + END_REACH);
    angles
}

type Vertices = (Vec<[f32; 3]>, Vec<[f32; 3]>, (f32, f32));

fn placed(spiral: &Spiral, places: &[Around]) -> Vertices {
    let mut positions = Vec::with_capacity(places.len());
    let mut normals = Vec::with_capacity(places.len());
    let mut extent = (f32::MAX, f32::MIN);
    for &place in places {
        let (at, reach) = spiral.wound(place);
        extent = (extent.0.min(reach), extent.1.max(reach));
        positions.push([at.x, at.y, 0.0]);
        normals.push([place.angle / TAU, 0.0, -1.0]);
    }
    (positions, normals, extent)
}

fn grid(columns: usize, rows: usize) -> Vec<u32> {
    let stride = super::painter::narrow(columns);
    let mut indices = Vec::with_capacity((columns - 1) * (rows - 1) * 6);
    for row in 0..super::painter::narrow(rows - 1) {
        for column in 0..stride - 1 {
            let at = row * stride + column;
            indices.extend_from_slice(&[
                at,
                at + stride,
                at + 1,
                at + 1,
                at + stride,
                at + stride + 1,
            ]);
        }
    }
    indices
}
