//! A picture drawn on a mesh: each triangle by rows, with the picture read at
//! steps the row adds up. Only a triangle that leans away from the eye takes
//! a division a pixel.

use std::ops::Range;

use super::{MeshPicture, MeshPlace, NEAR_PLANE, TextureEdges, mesh_picture::Texels};
use crate::whole;

// Takes the column and the row of the first pixel and the colours from there
// on.
pub(super) type PaintRow<'a> = dyn FnMut(i32, Range<i32>, &[[u8; 4]]) + 'a;

// The pixels of a row that go to `PaintRow` at once.
const RUN: u8 = 64;

// The least area of a triangle that can hold a pixel's centre, in pixels.
const LEAST_AREA: f32 = 1.0e-6;
// How far the depths of a triangle's corners may differ for its image to
// step evenly along a row: over a 4096 pixel image the error stays under
// half a pixel.
const EVEN_DEPTH: f32 = 1.0e-4;

// A corner of a triangle: x, y and w on the device, and its place in the
// image as a fraction of its size.
#[derive(Clone, Copy, Default)]
struct Corner {
    at: [f32; 3],
    uv: [f32; 2],
}

impl Corner {
    fn toward(self, other: Self, part: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * part;
        Self {
            at: [0, 1, 2].map(|at| mix(self.at[at], other.at[at])),
            uv: [0, 1].map(|at| mix(self.uv[at], other.uv[at])),
        }
    }
}

pub(super) fn paint_rows(
    place: &MeshPlace,
    picture: &MeshPicture,
    (columns, rows): (Range<i32>, Range<i32>),
    paint_row: &mut PaintRow<'_>,
) {
    let mesh = place.mesh();
    let (positions, uvs, normals) = (mesh.positions(), mesh.uvs(), mesh.normals());
    // A shape its texture wraps shows its far side, from within, behind its
    // near one.
    let eye = match mesh.texture_edges() {
        TextureEdges::Seams => place.eye(),
        TextureEdges::Outline => None,
    };
    let sides: &[bool] = if eye.is_some() {
        &[true, false]
    } else {
        &[true]
    };
    let mut triangles = Triangles {
        columns,
        rows,
        picture,
        paint: Paint {
            run: [[0; 4]; RUN as usize],
            row: paint_row,
        },
    };
    // Triangles that follow each other share corners.
    let mut recent = [(u32::MAX, Corner::default()); 4];
    let mut next = 0;
    let mut corner = |index: u32| {
        if let Some((_, corner)) = recent.iter().find(|(known, _)| *known == index) {
            return *corner;
        }
        let at = index as usize;
        let corner = Corner {
            at: place.shown(positions[at]),
            uv: uvs[at],
        };
        recent[next] = (index, corner);
        next = (next + 1) % recent.len();
        corner
    };
    for &away in sides {
        for indices in mesh.indices().as_chunks::<3>().0 {
            if let Some(eye) = eye
                && away
                    != turned_away(
                        indices.map(|at| (positions[at as usize], normals[at as usize])),
                        eye,
                    )
            {
                continue;
            }
            triangles.draw(indices.map(&mut corner));
        }
    }
}

// Whether the side a triangle's normals point to faces away from `eye`.
fn turned_away(corners: [([f32; 3], [f32; 3]); 3], eye: [f32; 3]) -> bool {
    let toward: f32 = corners
        .iter()
        .map(|(point, normal)| {
            (0..3)
                .map(|at| normal[at] * (eye[at] - point[at]))
                .sum::<f32>()
        })
        .sum();
    toward <= 0.0
}

struct Triangles<'a, 'p> {
    columns: Range<i32>,
    rows: Range<i32>,
    picture: &'a MeshPicture,
    paint: Paint<'a, 'p>,
}

// Where the colours of a row gather and where they go.
struct Paint<'a, 'p> {
    run: [[u8; 4]; RUN as usize],
    row: &'a mut PaintRow<'p>,
}

impl Triangles<'_, '_> {
    fn draw(&mut self, corners: [Corner; 3]) {
        if corners.iter().all(|corner| corner.at[2] >= NEAR_PLANE) {
            self.fill(corners);
            return;
        }
        // The part in front of the eye: a triangle, or a quad as two.
        let mut front = [Corner::default(); 4];
        let mut count = 0;
        for at in 0..3 {
            let (here, there) = (corners[at], corners[(at + 1) % 3]);
            let (w, next_w) = (here.at[2], there.at[2]);
            if w >= NEAR_PLANE {
                front[count] = here;
                count += 1;
            }
            if (w >= NEAR_PLANE) != (next_w >= NEAR_PLANE) {
                front[count] = here.toward(there, (NEAR_PLANE - w) / (next_w - w));
                count += 1;
            }
        }
        for last in 2..count {
            self.fill([front[0], front[last - 1], front[last]]);
        }
    }

    // Draws a triangle in front of the eye: the pixels whose centres it
    // holds. Triangles that share an edge share no pixel and leave none out.
    fn fill(&mut self, corners: [Corner; 3]) {
        let (columns, rows) = (self.columns.clone(), self.rows.clone());
        let points = corners.map(|corner| {
            let [x, y, w] = corner.at;
            [x / w, y / w]
        });
        let [a, b, c] = points;
        let (left, right) = (a[0].min(b[0]).min(c[0]), a[0].max(b[0]).max(c[0]));
        let top = first_centre(a[1].min(b[1]).min(c[1])).max(rows.start);
        let bottom = first_centre(a[1].max(b[1]).max(c[1])).min(rows.end);
        if top >= bottom
            || first_centre(right) <= columns.start
            || first_centre(left) >= columns.end
        {
            return;
        }
        let Some(image) = TriangleImage::on(corners, points, self.picture) else {
            return;
        };
        let edges = [Edge::of(a, b), Edge::of(b, c), Edge::of(c, a)];
        for y in top..bottom {
            let centre = y as f32 + 0.5;
            let (from, to) = Edge::between(&edges, centre);
            let from = first_centre(from).max(columns.start);
            let to = first_centre(to).min(columns.end);
            if from < to {
                image.draw_row([from, y], to - from, &mut self.paint);
            }
        }
    }
}

// The image as one triangle shows it.
struct TriangleImage<'a> {
    texels: Texels<'a>,
    // The texel at a pixel, over the depth there where the triangle leans.
    u: Slope,
    v: Slope,
    // One over the distance from the eye, for a triangle that leans.
    lean: Option<Slope>,
}

impl<'a> TriangleImage<'a> {
    fn on(corners: [Corner; 3], points: [[f32; 2]; 3], picture: &'a MeshPicture) -> Option<Self> {
        let [a, b, c] = points;
        let area = cross(a, b, c);
        if area.abs() < LEAST_AREA {
            return None;
        }
        let [ua, ub, uc] = corners.map(|corner| corner.uv);
        let (texels, size) = picture.at_density((cross(ua, ub, uc) / area).abs())?;
        let depths = corners.map(|corner| 1.0 / corner.at[2]);
        let deepest = depths[0].max(depths[1]).max(depths[2]);
        let nearest = depths[0].min(depths[1]).min(depths[2]);
        let leans = deepest - nearest > EVEN_DEPTH * deepest;
        let along = |axis: usize| {
            let values = [0, 1, 2].map(|at| {
                let texel = corners[at].uv[axis] * size[axis] - 0.5;
                if leans { texel * depths[at] } else { texel }
            });
            Slope::over(points, area, values)
        };
        Some(Self {
            texels,
            u: along(0),
            v: along(1),
            lean: leans.then(|| Slope::over(points, area, depths)),
        })
    }

    // Draws the `length` pixels of a row from `first` on.
    fn draw_row(&self, first: [i32; 2], length: i32, paint: &mut Paint<'_, '_>) {
        let start = first.map(|at| at as f32 + 0.5);
        let (mut u, mut v) = (self.u.at(start), self.v.at(start));
        let Some(depth) = &self.lean else {
            let mut place = [fixed(u), fixed(v)];
            let step = [fixed_step(self.u.across), fixed_step(self.v.across)];
            self.read(first, length, paint, || {
                let here = place;
                place = [
                    place[0].wrapping_add(step[0]),
                    place[1].wrapping_add(step[1]),
                ];
                here
            });
            return;
        };
        let mut near = depth.at(start);
        self.read(first, length, paint, || {
            let w = 1.0 / near;
            let here = [fixed(u * w), fixed(v * w)];
            u += self.u.across;
            v += self.v.across;
            near += depth.across;
            here
        });
    }

    // Paints `length` pixels from the texels that `next` names for each in
    // turn.
    #[inline]
    fn read(
        &self,
        [mut x, y]: [i32; 2],
        length: i32,
        paint: &mut Paint<'_, '_>,
        mut next: impl FnMut() -> [i32; 2],
    ) {
        let mut left = length;
        while left > 0 {
            let wide = left.min(i32::from(RUN));
            let run = &mut paint.run[..wide.unsigned_abs() as usize];
            if self.texels.opaque {
                run.fill_with(|| self.texels.mixed(next()));
            } else {
                run.fill_with(|| self.texels.weighed(next()));
            }
            (paint.row)(y, x..x + wide, run);
            x += wide;
            left -= wide;
        }
    }
}

// Twice the area of a triangle, signed by the way it turns.
fn cross(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
}

// The first pixel whose centre lies at `edge` or past it.
fn first_centre(edge: f32) -> i32 {
    whole::to_i32(whole::ceil(edge - 0.5))
}

// A side of a triangle, from its upper end down.
struct Edge {
    top: f32,
    bottom: f32,
    x: f32,
    slope: f32,
}

impl Edge {
    // The same for both triangles at the side, so their rows meet.
    fn of(a: [f32; 2], b: [f32; 2]) -> Self {
        let (upper, lower) = if (a[1], a[0]) <= (b[1], b[0]) {
            (a, b)
        } else {
            (b, a)
        };
        Self {
            top: upper[1],
            bottom: lower[1],
            x: upper[0],
            slope: (lower[0] - upper[0]) / (lower[1] - upper[1]),
        }
    }

    fn holds(&self, y: f32) -> bool {
        self.top <= y && y < self.bottom
    }

    fn at(&self, y: f32) -> f32 {
        self.x + (y - self.top) * self.slope
    }

    // Where the row at `y` enters the triangle of `edges` and leaves it.
    fn between(edges: &[Self; 3], y: f32) -> (f32, f32) {
        edges
            .iter()
            .filter(|edge| edge.holds(y))
            .map(|edge| edge.at(y))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(from, to), x| {
                (from.min(x), to.max(x))
            })
    }
}

// A value that changes evenly over a triangle.
#[derive(Clone, Copy)]
struct Slope {
    origin: [f32; 2],
    value: f32,
    across: f32,
    down: f32,
}

impl Slope {
    fn over([a, b, c]: [[f32; 2]; 3], area: f32, values: [f32; 3]) -> Self {
        let (ab, ac) = (values[1] - values[0], values[2] - values[0]);
        Self {
            origin: a,
            value: values[0],
            across: (ab * (c[1] - a[1]) - ac * (b[1] - a[1])) / area,
            down: (ac * (b[0] - a[0]) - ab * (c[0] - a[0])) / area,
        }
    }

    fn at(&self, [x, y]: [f32; 2]) -> f32 {
        self.value + (x - self.origin[0]) * self.across + (y - self.origin[1]) * self.down
    }
}

// Texels in 16 bits past the point.
fn fixed(texel: f32) -> i32 {
    whole::to_i32(texel * 65536.0)
}

fn fixed_step(texels: f32) -> i32 {
    whole::to_i32(whole::round(texels * 65536.0))
}
