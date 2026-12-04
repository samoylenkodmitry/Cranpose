use std::ops::{Add, Mul, Neg, Sub};

/// A point or a direction in a 3D scene. Scene space uses logical pixels with
/// x to the right, y down and z away from the viewer, so a scene seen from
/// straight ahead lines up with the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    /// Distance to the right.
    pub x: f32,
    /// Distance down.
    pub y: f32,
    /// Distance away from the viewer.
    pub z: f32,
}

impl Vec3 {
    /// The origin.
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);

    /// A vector from its three coordinates.
    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    /// The vector as an array of its coordinates.
    #[inline]
    pub const fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    /// The vector from an array of its coordinates.
    #[inline]
    pub const fn from_array([x, y, z]: [f32; 3]) -> Self {
        Self { x, y, z }
    }

    /// The dot product.
    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// The cross product. In scene space x cross y is z.
    #[inline]
    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// The vector's length.
    #[inline]
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    /// The vector scaled to length one, or `None` for a vector of no length.
    #[inline]
    pub fn normalized(self) -> Option<Self> {
        let length = self.length();
        (length.is_normal()).then(|| self * (1.0 / length))
    }

    /// The point `t` of the way from `self` to `other`.
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        self + (other - self) * t
    }

    /// The lower of each coordinate of `self` and `other`.
    #[inline]
    pub fn min(self, other: Self) -> Self {
        Self::new(
            self.x.min(other.x),
            self.y.min(other.y),
            self.z.min(other.z),
        )
    }

    /// The higher of each coordinate of `self` and `other`.
    #[inline]
    pub fn max(self, other: Self) -> Self {
        Self::new(
            self.x.max(other.x),
            self.y.max(other.y),
            self.z.max(other.z),
        )
    }
}

impl Add for Vec3 {
    type Output = Self;

    #[inline]
    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    #[inline]
    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Self;

    #[inline]
    fn mul(self, factor: f32) -> Self {
        Self::new(self.x * factor, self.y * factor, self.z * factor)
    }
}

impl Neg for Vec3 {
    type Output = Self;

    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

/// A 4x4 matrix that moves, turns and scales points in 3D. It maps a point
/// `p` to `M * (p, 1)`, so the last column holds the translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    rows: [[f32; 4]; 4],
}

impl Default for Mat4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mat4 {
    /// The matrix that leaves every point where it is.
    pub const IDENTITY: Self = Self::from_rows([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);

    /// The matrix with these rows.
    pub const fn from_rows(rows: [[f32; 4]; 4]) -> Self {
        Self { rows }
    }

    /// The matrix's rows.
    pub const fn rows(&self) -> [[f32; 4]; 4] {
        self.rows
    }

    /// The matrix whose columns map the x, y and z axes onto `x`, `y` and
    /// `z` and the origin onto `origin`.
    pub const fn from_axes(x: Vec3, y: Vec3, z: Vec3, origin: Vec3) -> Self {
        Self::from_rows([
            [x.x, y.x, z.x, origin.x],
            [x.y, y.y, z.y, origin.y],
            [x.z, y.z, z.z, origin.z],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Moves every point by `offset`.
    pub const fn translation(offset: Vec3) -> Self {
        Self::from_axes(
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            offset,
        )
    }

    /// Scales each axis by its factor about the origin.
    pub const fn scaling(factors: Vec3) -> Self {
        Self::from_axes(
            Vec3::new(factors.x, 0.0, 0.0),
            Vec3::new(0.0, factors.y, 0.0),
            Vec3::new(0.0, 0.0, factors.z),
            Vec3::ZERO,
        )
    }

    /// Turns points about the x axis by `radians`. A positive angle tips the
    /// y axis, which points down, away from the viewer.
    pub fn rotation_x(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self::from_axes(
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, cos, sin),
            Vec3::new(0.0, -sin, cos),
            Vec3::ZERO,
        )
    }

    /// Turns points about the y axis by `radians`. A positive angle swings
    /// the x axis away from the viewer.
    pub fn rotation_y(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self::from_axes(
            Vec3::new(cos, 0.0, sin),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(-sin, 0.0, cos),
            Vec3::ZERO,
        )
    }

    /// Turns points about the z axis by `radians`. A positive angle turns
    /// clockwise on screen.
    pub fn rotation_z(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self::from_axes(
            Vec3::new(cos, sin, 0.0),
            Vec3::new(-sin, cos, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::ZERO,
        )
    }

    /// This matrix followed by `next`: `next * self`.
    pub fn then(&self, next: &Self) -> Self {
        if self.is_identity() {
            return *next;
        }
        if next.is_identity() {
            return *self;
        }
        let mut rows = [[0.0; 4]; 4];
        for (dst, &row) in rows.iter_mut().zip(&next.rows) {
            *dst = mul_row(row, &self.rows);
        }
        Self::from_rows(rows)
    }

    #[inline(never)]
    fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    #[expect(clippy::float_cmp, reason = "exact affine bottom row check")]
    pub(super) fn is_affine(&self) -> bool {
        self.rows[3] == [0.0, 0.0, 0.0, 1.0]
    }

    pub(super) fn product_row(&self, next: &Self, row: usize) -> [f32; 4] {
        mul_row(next.rows[row], &self.rows)
    }

    /// Maps `point`, dividing by the resulting w.
    #[inline(never)]
    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        let [x, y, z, w] = self.transform_homogeneous(point);
        if w == 1.0 || w == 0.0 {
            Vec3::new(x, y, z)
        } else {
            let inv = 1.0 / w;
            Vec3::new(x * inv, y * inv, z * inv)
        }
    }

    /// Maps `point` and returns all four coordinates of the result, before
    /// any division by w.
    pub fn transform_homogeneous(&self, point: Vec3) -> [f32; 4] {
        let r = self.rows;
        [
            r[0][0] * point.x + r[0][1] * point.y + r[0][2] * point.z + r[0][3],
            r[1][0] * point.x + r[1][1] * point.y + r[1][2] * point.z + r[1][3],
            r[2][0] * point.x + r[2][1] * point.y + r[2][2] * point.z + r[2][3],
            r[3][0] * point.x + r[3][1] * point.y + r[3][2] * point.z + r[3][3],
        ]
    }

    /// Maps a direction: the translation does not apply.
    #[inline(never)]
    pub fn transform_vector(&self, vector: Vec3) -> Vec3 {
        let r = self.rows;
        Vec3::new(
            r[0][0] * vector.x + r[0][1] * vector.y + r[0][2] * vector.z,
            r[1][0] * vector.x + r[1][1] * vector.y + r[1][2] * vector.z,
            r[2][0] * vector.x + r[2][1] * vector.y + r[2][2] * vector.z,
        )
    }

    /// How long the map makes a unit length, averaged over the three axes:
    /// the cube root of how much it scales volume.
    pub fn length_scale(&self) -> f32 {
        let axis = |axis: Vec3| self.transform_vector(axis).length();
        (axis(Vec3::new(1.0, 0.0, 0.0))
            * axis(Vec3::new(0.0, 1.0, 0.0))
            * axis(Vec3::new(0.0, 0.0, 1.0)))
        .cbrt()
    }

    /// The transpose.
    pub fn transpose(&self) -> Self {
        let m = self.rows;
        Self::from_rows([
            [m[0][0], m[1][0], m[2][0], m[3][0]],
            [m[0][1], m[1][1], m[2][1], m[3][1]],
            [m[0][2], m[1][2], m[2][2], m[3][2]],
            [m[0][3], m[1][3], m[2][3], m[3][3]],
        ])
    }

    /// The inverse, or `None` when the matrix flattens space.
    pub fn inverse(&self) -> Option<Self> {
        const PAIRS: [(usize, usize); 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
        const COLS: [[usize; 3]; 4] = [[1, 2, 3], [0, 2, 3], [0, 1, 3], [0, 1, 2]];
        const DETS: [[usize; 3]; 4] = [[5, 4, 3], [5, 2, 1], [4, 2, 0], [3, 1, 0]];
        let m = self.rows;
        let det2 = |a: [f32; 4], b: [f32; 4]| PAIRS.map(|(i, j)| a[i] * b[j] - b[i] * a[j]);
        let s = det2(m[0], m[1]);
        let c = det2(m[2], m[3]);
        let determinant =
            s[0] * c[5] - s[1] * c[4] + s[2] * c[3] + s[3] * c[2] - s[4] * c[1] + s[5] * c[0];
        if !determinant.is_normal() {
            return None;
        }
        let scale = 1.0 / determinant;
        let mut out = [[0.0; 4]; 4];
        for row in 0..4 {
            let [c0, c1, c2] = COLS[row];
            let [d0, d1, d2] = DETS[row];
            let row_scale = if row & 1 == 0 { scale } else { -scale };
            for col in 0..4 {
                let src = m[col ^ 1];
                let d = if col < 2 { &c } else { &s };
                let value = src[c0] * d[d0] - src[c1] * d[d1] + src[c2] * d[d2];
                out[row][col] = if col & 1 == 0 {
                    value * row_scale
                } else {
                    -value * row_scale
                };
            }
        }
        Some(Self::from_rows(out))
    }
}

#[inline(never)]
fn mul_row(r: [f32; 4], b: &[[f32; 4]; 4]) -> [f32; 4] {
    [
        r[0] * b[0][0] + r[1] * b[1][0] + r[2] * b[2][0] + r[3] * b[3][0],
        r[0] * b[0][1] + r[1] * b[1][1] + r[2] * b[2][1] + r[3] * b[3][1],
        r[0] * b[0][2] + r[1] * b[1][2] + r[2] * b[2][2] + r[3] * b[3][2],
        r[0] * b[0][3] + r[1] * b[1][3] + r[2] * b[2][3] + r[3] * b[3][3],
    ]
}
