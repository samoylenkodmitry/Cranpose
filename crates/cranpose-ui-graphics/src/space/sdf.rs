//! Meshes from signed distance fields: the surface where a field is zero,
//! found on a grid by surface nets.

use std::f32::consts::{PI, TAU};

use super::{Mesh, MeshError, Vec3};

const BITS: usize = u64::BITS as usize;

/// The corners of a grid cell, as offsets along x, y and z.
const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [0, 1, 0],
    [1, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [0, 1, 1],
    [1, 1, 1],
];

/// The edges of a grid cell, as pairs of its corners.
const EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [2, 3],
    [4, 5],
    [6, 7],
    [0, 2],
    [1, 3],
    [4, 6],
    [5, 7],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

/// For each axis, the step along a grid edge, and the four cells around the
/// edge, as offsets back from its start, in turn around the edge.
const AROUND_EDGES: [([usize; 3], [[usize; 3]; 4]); 3] = [
    ([1, 0, 0], [[0, 1, 1], [0, 0, 1], [0, 0, 0], [0, 1, 0]]),
    ([0, 1, 0], [[1, 0, 1], [1, 0, 0], [0, 0, 0], [0, 0, 1]]),
    ([0, 0, 1], [[1, 1, 0], [0, 1, 0], [0, 0, 0], [1, 0, 0]]),
];

/// A field sampled on the points of a grid of `cells` cells along each side
/// of the box from `low` with cells of `step`.
struct Samples {
    values: Vec<f32>,
    /// A bit for each point inside the shape, `words` words for each row
    /// along x: the surface crosses few of a grid's cells, and a word tells
    /// of 64 of them at once.
    inside: Vec<u64>,
    words: usize,
    cells: usize,
    low: Vec3,
    step: Vec3,
}

impl Samples {
    fn of(field: &impl Fn(Vec3) -> f32, (low, high): (Vec3, Vec3), cells: usize) -> Self {
        let side = cells as f32;
        let step = Vec3::new(
            (high.x - low.x) / side,
            (high.y - low.y) / side,
            (high.z - low.z) / side,
        );
        let points = cells + 1;
        let words = points.div_ceil(BITS);
        let mut values = Vec::with_capacity(points * points * points);
        let mut inside = Vec::with_capacity(words * points * points);
        for k in 0..points {
            for j in 0..points {
                for first in (0..points).step_by(BITS) {
                    let mut word = 0;
                    for i in first..points.min(first + BITS) {
                        let value = field(Self::place(low, step, [i, j, k]));
                        values.push(value);
                        word |= u64::from(value < 0.0) << (i - first);
                    }
                    inside.push(word);
                }
            }
        }
        Self {
            values,
            inside,
            words,
            cells,
            low,
            step,
        }
    }

    fn place(low: Vec3, step: Vec3, [i, j, k]: [usize; 3]) -> Vec3 {
        Vec3::new(
            low.x + step.x * i as f32,
            low.y + step.y * j as f32,
            low.z + step.z * k as f32,
        )
    }

    fn point(&self, at: [usize; 3]) -> Vec3 {
        Self::place(self.low, self.step, at)
    }

    fn value(&self, [i, j, k]: [usize; 3]) -> f32 {
        let points = self.cells + 1;
        self.values[(k * points + j) * points + i]
    }

    /// The points inside the shape among the 64 from word `word` of the row
    /// at `[j, k]`, and among the 64 that lie one step along x from those.
    fn inside(&self, word: usize, [j, k]: [usize; 2]) -> [u64; 2] {
        let row = (k * (self.cells + 1) + j) * self.words;
        let row = &self.inside[row..row + self.words];
        let after = row.get(word + 1).map_or(0, |after| after << (BITS - 1));
        [row[word], (row[word] >> 1) | after]
    }

    /// The columns of the cells `crossed` tells of, word by word.
    fn columns(&self, crossed: impl Fn(usize) -> u64) -> impl Iterator<Item = usize> {
        let cells = self.cells;
        (0..self.words)
            .flat_map(move |word| {
                let mut left = crossed(word);
                std::iter::from_fn(move || {
                    let bit = left.trailing_zeros() as usize;
                    left &= left.wrapping_sub(1);
                    (bit < BITS).then_some(word * BITS + bit)
                })
            })
            .take_while(move |&column| column < cells)
    }

    /// The columns of the cells that the surface crosses in the row of cells
    /// at `[j, k]`: those with corners on both sides.
    fn crossed_cells(&self, [j, k]: [usize; 2]) -> impl Iterator<Item = usize> {
        self.columns(move |word| {
            let rows = [[j, k], [j + 1, k], [j, k + 1], [j + 1, k + 1]];
            let (any, all) = rows
                .into_iter()
                .flat_map(|row| self.inside(word, row))
                .fold((0, !0), |(any, all), bits| (any | bits, all & bits));
            any & !all
        })
    }

    /// The columns of the grid edges that the surface crosses among those
    /// that start in the row at `[j, k]` and run along `step`.
    fn crossed_edges(
        &self,
        [j, k]: [usize; 2],
        [di, dj, dk]: [usize; 3],
    ) -> impl Iterator<Item = usize> {
        self.columns(move |word| {
            self.inside(word, [j, k])[0] ^ self.inside(word, [j + dj, k + dk])[di]
        })
    }

    /// Where the surface crosses the cell at `cell`, which has corners on
    /// both sides: the mean of the points where it crosses the cell's edges.
    fn cell_point(&self, [i, j, k]: [usize; 3]) -> Vec3 {
        let corners = CORNERS.map(|[di, dj, dk]| {
            let corner = [i + di, j + dj, k + dk];
            (self.value(corner), self.point(corner))
        });
        let (mut sum, mut count) = (Vec3::ZERO, 0.0);
        for [a, b] in EDGES {
            let ((va, pa), (vb, pb)) = (corners[a], corners[b]);
            if (va < 0.0) == (vb < 0.0) {
                continue;
            }
            sum = sum + pa + (pb - pa) * (va / (va - vb));
            count += 1.0;
        }
        sum * (1.0 / count)
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "constructor by its parser")]
impl Mesh {
    /// The surface where `field` is zero within the box from `bounds.0` to
    /// `bounds.1`: a signed distance field, negative inside the shape,
    /// sampled on a grid of `resolution` cells along each side of the box.
    /// The normals follow the field's gradient, and the texture wraps the
    /// shape as it wraps [`Mesh::sphere`], seen from the middle of the box:
    /// its middle faces the viewer, its left and right edges meet at the
    /// back and its top and bottom edges are the poles. A field that changes
    /// gives a shape that changes: build the mesh again for each new shape.
    pub fn from_sdf(
        field: impl Fn(Vec3) -> f32,
        bounds: (Vec3, Vec3),
        resolution: u32,
    ) -> Result<Self, MeshError> {
        let cells = resolution.max(2) as usize;
        let samples = Samples::of(&field, bounds, cells);
        let middle = (bounds.0 + bounds.1) * 0.5;
        let reach = samples.step.x.min(samples.step.y).min(samples.step.z) * 0.5;
        let mut net = Net::default();
        let mut cell_vertices = vec![0; cells * cells * cells];
        for k in 0..cells {
            for j in 0..cells {
                for i in samples.crossed_cells([j, k]) {
                    let point = samples.cell_point([i, j, k]);
                    cell_vertices[(k * cells + j) * cells + i] =
                        net.vertex(point, gradient(&field, point, reach), middle);
                }
            }
        }
        // Each grid edge the surface crosses joins the four cells around it.
        for (step, around) in AROUND_EDGES {
            let back = |axis: usize| usize::from(step[axis] == 0);
            for k in back(2)..cells {
                for j in back(1)..cells {
                    for i in samples.crossed_edges([j, k], step) {
                        if i < back(0) {
                            continue;
                        }
                        let cells_around = around.map(|[di, dj, dk]| {
                            cell_vertices[((k - dk) * cells + j - dj) * cells + i - di]
                        });
                        net.quad(cells_around, samples.value([i, j, k]) < 0.0);
                    }
                }
            }
        }
        Self::new(net.positions, net.uvs, Some(net.normals), net.indices)
    }
}

/// The vertices and triangles of a surface net as it grows.
#[derive(Default)]
struct Net {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    /// For each vertex, the copy of it whose texture coordinate lies one
    /// turn on, for the triangles that cross the seam at the back.
    turned: Vec<u32>,
}

impl Net {
    fn vertex(&mut self, point: Vec3, normal: Vec3, middle: Vec3) -> u32 {
        let index = self.positions.len() as u32;
        self.positions.push([point.x, point.y, point.z]);
        self.normals.push([normal.x, normal.y, normal.z]);
        self.uvs.push(wrapped_uv(point - middle));
        self.turned.push(u32::MAX);
        index
    }

    /// Two triangles over the four cells around a grid edge that the surface
    /// crosses, which starts inside the shape when `leaves`.
    fn quad(&mut self, around: [u32; 4], leaves: bool) {
        // The quad turns to face the outside, where the field grows.
        let [a, b, c, d] = if leaves {
            around
        } else {
            [around[0], around[3], around[2], around[1]]
        };
        self.triangle([a, b, c]);
        self.triangle([a, c, d]);
    }

    /// A triangle; one that crosses the texture's seam takes the copies of
    /// its corners on the far side of the seam.
    fn triangle(&mut self, corners: [u32; 3]) {
        let us = [
            self.uvs[corners[0] as usize][0],
            self.uvs[corners[1] as usize][0],
            self.uvs[corners[2] as usize][0],
        ];
        let crosses = us.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            - us.iter().copied().fold(f32::INFINITY, f32::min)
            > 0.5;
        for (corner, u) in corners.into_iter().zip(us) {
            let index = if crosses && u < 0.5 {
                self.turned_copy(corner)
            } else {
                corner
            };
            self.indices.push(index);
        }
    }

    fn turned_copy(&mut self, corner: u32) -> u32 {
        let at = corner as usize;
        if self.turned[at] == u32::MAX {
            self.turned[at] = self.positions.len() as u32;
            self.positions.push(self.positions[at]);
            self.normals.push(self.normals[at]);
            let [u, v] = self.uvs[at];
            self.uvs.push([u + 1.0, v]);
            self.turned.push(u32::MAX);
        }
        self.turned[at]
    }
}

/// The texture coordinate of the point in `direction` from a shape's
/// middle, as [`Mesh::sphere`] lays its texture.
fn wrapped_uv(direction: Vec3) -> [f32; 2] {
    let Some(direction) = direction.normalized() else {
        return [0.5, 0.5];
    };
    [
        direction.x.atan2(-direction.z) / TAU + 0.5,
        (-direction.y).clamp(-1.0, 1.0).acos() / PI,
    ]
}

/// The direction the field grows fastest at `point`, from steps of `reach`.
fn gradient(field: &impl Fn(Vec3) -> f32, point: Vec3, reach: f32) -> Vec3 {
    let along = |axis: Vec3| field(point + axis * reach) - field(point - axis * reach);
    Vec3::new(
        along(Vec3::new(1.0, 0.0, 0.0)),
        along(Vec3::new(0.0, 1.0, 0.0)),
        along(Vec3::new(0.0, 0.0, 1.0)),
    )
    .normalized()
    .unwrap_or(Vec3::new(0.0, 0.0, -1.0))
}
