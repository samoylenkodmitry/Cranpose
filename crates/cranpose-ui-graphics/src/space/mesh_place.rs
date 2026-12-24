//! Where a scene's camera shows a mesh.

use std::{fmt, sync::Arc};

use super::{Camera, Mat4, Mesh, NEAR_PLANE, Vec3};
use crate::{ProjectiveTransform, Rect, Size};

/// A mesh as a camera shows it on the device.
#[derive(Clone, PartialEq)]
pub struct MeshPlace {
    mesh: Arc<Mesh>,
    // What gives a point of the mesh its x, y and w on the device.
    rows: [[f32; 4]; 3],
    reach: Rect,
}

impl fmt::Debug for MeshPlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("MeshPlace")
            .field(&self.mesh.id())
            .field(&self.rows)
            .finish()
    }
}

impl MeshPlace {
    // `mesh`, which `transform` places in the space of `camera`. The camera
    // fills a layer of `viewport`, which `to_device` places.
    pub(super) fn seen_by(
        camera: &Camera,
        viewport: Size,
        to_device: ProjectiveTransform,
        (mesh, transform): (&Arc<Mesh>, &Mat4),
    ) -> Self {
        let to_camera = transform.then(&camera.view);
        let (center_x, center_y) = (viewport.width * 0.5, viewport.height * 0.5);
        let device = to_device.matrix();
        let column = |v: Vec3| {
            let w = v.z / camera.focal_length;
            let shown = [v.x + center_x * w, v.y + center_y * w, w];
            device.map(|row| row[0] * shown[0] + row[1] * shown[1] + row[2] * shown[2])
        };
        let columns = [
            column(to_camera.transform_vector(Vec3::new(1.0, 0.0, 0.0))),
            column(to_camera.transform_vector(Vec3::new(0.0, 1.0, 0.0))),
            column(to_camera.transform_vector(Vec3::new(0.0, 0.0, 1.0))),
            column(to_camera.transform_point(Vec3::ZERO)),
        ];
        let rows = [0, 1, 2].map(|row| columns.map(|column| column[row]));
        Self {
            mesh: Arc::clone(mesh),
            rows,
            reach: reach(mesh, &rows),
        }
    }

    /// The device pixels the mesh can reach: the box around its bounds, or
    /// far more than a device shows where a corner of them is behind the
    /// eye.
    pub fn reach(&self) -> Rect {
        self.reach
    }

    /// Moves the mesh `dx` pixels to the right and `dy` down.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let [x, y, w] = &mut self.rows;
        for ((x, y), w) in x.iter_mut().zip(y).zip(w) {
            *x += dx * *w;
            *y += dy * *w;
        }
        self.reach = self.reach.translate(dx, dy);
    }

    pub(super) fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    pub(super) fn shown(&self, point: [f32; 3]) -> [f32; 3] {
        shown(&self.rows, point)
    }

    // The eye in the mesh's coordinates: the point with no x, y and w.
    // `None` for a mesh placed flat.
    pub(super) fn eye(&self) -> Option<[f32; 3]> {
        let [a, b, c] = self.rows;
        let cross = |p: [f32; 4], q: [f32; 4]| {
            [
                p[1] * q[2] - p[2] * q[1],
                p[2] * q[0] - p[0] * q[2],
                p[0] * q[1] - p[1] * q[0],
            ]
        };
        let (bc, ca, ab) = (cross(b, c), cross(c, a), cross(a, b));
        let volume = a[0] * bc[0] + a[1] * bc[1] + a[2] * bc[2];
        volume
            .is_normal()
            .then(|| [0, 1, 2].map(|at| -(a[3] * bc[at] + b[3] * ca[at] + c[3] * ab[at]) / volume))
    }
}

fn shown(rows: &[[f32; 4]; 3], point: [f32; 3]) -> [f32; 3] {
    rows.map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3])
}

fn reach(mesh: &Mesh, rows: &[[f32; 4]; 3]) -> Rect {
    let (low, high) = mesh.bounds();
    let (mut left, mut top) = (f32::INFINITY, f32::INFINITY);
    let (mut right, mut bottom) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for corner in 0..8 {
        let pick = |bit: u8, low: f32, high: f32| if corner & bit == 0 { low } else { high };
        let [x, y, w] = shown(
            rows,
            [
                pick(1, low.x, high.x),
                pick(2, low.y, high.y),
                pick(4, low.z, high.z),
            ],
        );
        if w < NEAR_PLANE {
            const FAR: f32 = 1.0e6;
            return Rect {
                x: -FAR,
                y: -FAR,
                width: 2.0 * FAR,
                height: 2.0 * FAR,
            };
        }
        (left, right) = (left.min(x / w), right.max(x / w));
        (top, bottom) = (top.min(y / w), bottom.max(y / w));
    }
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}
