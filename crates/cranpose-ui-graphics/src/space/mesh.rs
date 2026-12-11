use std::{
    f32::consts::PI,
    fmt,
    sync::{Arc, OnceLock, atomic::Ordering},
};

use portable_atomic::AtomicU64;

use super::math::{Mat4, Vec3};

static NEXT_MESH_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_INDICES_ID: AtomicU64 = AtomicU64::new(1);

/// Why the parts given to [`Mesh::new`] do not make a mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshError {
    /// The texture coordinates or the normals do not have one entry for
    /// each position.
    AttributeCountMismatch,
    /// The number of indices is not a multiple of three.
    IndicesNotTriangles,
    /// An index names a vertex past the last one.
    IndexOutOfRange,
    /// The mesh has no triangle.
    Empty,
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AttributeCountMismatch => {
                "texture coordinates and normals need one entry for each position"
            }
            Self::IndicesNotTriangles => "the index count is not a multiple of three",
            Self::IndexOutOfRange => "an index names a vertex past the last one",
            Self::Empty => "the mesh has no triangle",
        })
    }
}

impl std::error::Error for MeshError {}

/// What the edges of a mesh's texture are on the mesh, which decides how
/// its outline is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureEdges {
    /// Seams, or no edges at all: the texture wraps a closed shape, as on a
    /// sphere, or each face shows it whole, as on a cube. The renderer
    /// draws the mesh's outline as its triangles cover pixels.
    #[default]
    Seams,
    /// The mesh's outline: the mesh is an open sheet, as a plane or a cloth,
    /// whose edges are the texture's edges. The renderer covers a pixel the
    /// outline crosses in part, so the outline shows smooth at any angle.
    Outline,
}

/// Where a ray meets a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshHit {
    /// How far along the ray the hit is, in units of the ray's direction.
    pub distance: f32,
    /// The index of the triangle that the ray meets.
    pub triangle: u32,
    /// The texture coordinate at the hit.
    pub uv: [f32; 2],
}

/// The point of a placed mesh nearest some point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshContact {
    /// The nearest point.
    pub point: Vec3,
    /// How far it lies from the point asked about.
    pub distance: f32,
    /// The texture coordinate there.
    pub uv: [f32; 2],
}

#[derive(Clone, Copy)]
struct UvProbeHit {
    corners: [u32; 3],
    weights: [f32; 3],
}

// Immutable mesh topology shared across frames derived via `Mesh::with_vertices`,
// together with the cached triangle/barycentric hits for `TEXTURE_PROBES`.
struct MeshTopology {
    indices_id: u64,
    uvs: Box<[[f32; 2]]>,
    indices: Box<[u32]>,
    texture_probes: OnceLock<[Option<UvProbeHit>; TEXTURE_PROBES.len()]>,
}

#[derive(Clone, Copy)]
struct CachedTexturePlane {
    plane: TexturePlane,
    flat: bool,
}

/// Triangles in 3D that a composable can be drawn on.
///
/// Each vertex has a position, a normal and a texture coordinate. A
/// composable drawn on the mesh shows its content point `(x, y)` where the
/// texture coordinate is `(x / width, y / height)`: `(0, 0)` is the content's
/// top left corner and `(1, 1)` its bottom right.
///
/// ```
/// use cranpose_ui_graphics::space::{Mesh, Vec3};
///
/// let sphere = Mesh::sphere(32, 16);
/// // The middle of the texture faces the viewer.
/// let front = sphere
///     .point_at([0.5, 0.5])
///     .expect("the sphere covers its texture");
/// assert!((front - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-3);
/// ```
///
/// Two meshes are equal when they are the same mesh: a mesh does not change
/// once made.
pub struct Mesh {
    id: u64,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    topology: Arc<MeshTopology>,
    texture_edges: TextureEdges,
    texture_plane: OnceLock<Option<CachedTexturePlane>>,
    bounds: OnceLock<(Vec3, Vec3)>,
}

impl PartialEq for Mesh {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl fmt::Debug for Mesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mesh")
            .field("id", &self.id)
            .field("vertices", &self.positions.len())
            .field("triangles", &self.triangle_count())
            .finish()
    }
}

/// The plane that carries texture coordinates onto a mesh: `(u, v)` lies at
/// `origin + u_axis * u + v_axis * v`. A flat mesh lies in it; a curved one
/// touches it where the texture's middle lies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TexturePlane {
    /// Where `(0, 0)` lies.
    pub origin: Vec3,
    /// The step from `(0, 0)` to `(1, 0)`.
    pub u_axis: Vec3,
    /// The step from `(0, 0)` to `(0, 1)`.
    pub v_axis: Vec3,
}

impl Mesh {
    /// A mesh from its vertices and the indices of its triangles' corners,
    /// three to a triangle. Without `normals`, each vertex takes the mean
    /// direction of the triangles around it.
    pub fn new(
        positions: Vec<[f32; 3]>,
        uvs: Vec<[f32; 2]>,
        normals: Option<Vec<[f32; 3]>>,
        indices: Vec<u32>,
    ) -> Result<Self, MeshError> {
        if uvs.len() != positions.len()
            || normals
                .as_ref()
                .is_some_and(|normals| normals.len() != positions.len())
        {
            return Err(MeshError::AttributeCountMismatch);
        }
        if !indices.len().is_multiple_of(3) {
            return Err(MeshError::IndicesNotTriangles);
        }
        if indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if indices
            .iter()
            .any(|&index| index as usize >= positions.len())
        {
            return Err(MeshError::IndexOutOfRange);
        }
        let normals = normals.unwrap_or_else(|| smooth_normals(&positions, &indices));
        Ok(Self::assembled(positions, uvs, normals, indices))
    }

    /// A mesh with new vertex positions and normals that keeps this mesh's
    /// texture coordinates, triangle indices and texture edges.
    ///
    /// Renderers reuse the index buffer across frames when a mesh deforms
    /// through this method.
    pub fn with_vertices(
        &self,
        positions: Vec<[f32; 3]>,
        normals: Option<Vec<[f32; 3]>>,
    ) -> Result<Self, MeshError> {
        if positions.len() != self.positions.len()
            || normals
                .as_ref()
                .is_some_and(|normals| normals.len() != positions.len())
        {
            return Err(MeshError::AttributeCountMismatch);
        }
        let normals = normals.unwrap_or_else(|| smooth_normals(&positions, &self.topology.indices));
        Ok(Self {
            id: NEXT_MESH_ID.fetch_add(1, Ordering::Relaxed),
            positions,
            normals,
            topology: Arc::clone(&self.topology),
            texture_edges: self.texture_edges,
            texture_plane: OnceLock::new(),
            bounds: OnceLock::new(),
        })
    }

    /// Consumes the mesh and returns its vertex position and normal buffers so
    /// a deforming mesh can refill them without allocating on later frames.
    pub fn into_vertices(self) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        (self.positions, self.normals)
    }

    /// The unit square from `(0, 0, 0)` to `(1, 1, 0)`, facing the viewer,
    /// with the texture coordinate equal to the position. Scaled by a
    /// composable's size it shows the composable as it is laid out.
    pub fn plane() -> Self {
        let mut parts = MeshParts::default();
        parts.quad(
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
        );
        parts.into_mesh().with_texture_edges(TextureEdges::Outline)
    }

    /// The mesh with `edges` as what its texture's edges are on it: an open
    /// sheet whose outline is the texture's edge, as a cloth, takes
    /// [`TextureEdges::Outline`] and shows a smooth outline. A mesh is
    /// [`TextureEdges::Seams`] unless made otherwise; [`plane`](Self::plane)
    /// is an outline.
    #[must_use]
    pub fn with_texture_edges(mut self, edges: TextureEdges) -> Self {
        self.texture_edges = edges;
        self
    }

    /// What the edges of the mesh's texture are on the mesh.
    pub fn texture_edges(&self) -> TextureEdges {
        self.texture_edges
    }

    /// The unit cube from `(-0.5, -0.5, -0.5)` to `(0.5, 0.5, 0.5)`. Each
    /// face shows the whole texture, upright when seen from outside; the top
    /// and bottom faces have the texture's top toward the back.
    pub fn cuboid() -> Self {
        let mut parts = MeshParts::default();
        let (x, y, z) = (
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        );
        let h = 0.5;
        parts.quad(Vec3::new(-h, -h, -h), x, y);
        parts.quad(Vec3::new(h, -h, h), -x, y);
        parts.quad(Vec3::new(-h, -h, h), -z, y);
        parts.quad(Vec3::new(h, -h, -h), z, y);
        parts.quad(Vec3::new(-h, -h, h), x, -z);
        parts.quad(Vec3::new(-h, h, -h), x, z);
        parts.into_mesh()
    }

    /// The sphere of radius one about the origin, with `segments` slices
    /// around and `rings` from top to bottom. The texture wraps around it
    /// once: its left and right edges meet at the back, its top and bottom
    /// edges are the poles, and its middle faces the viewer.
    pub fn sphere(segments: u32, rings: u32) -> Self {
        let (segments, rings) = (segments.max(3), rings.max(2));
        let columns = segments + 1;
        let mut positions = Vec::with_capacity((columns * (rings + 1)) as usize);
        let mut uvs = Vec::with_capacity(positions.capacity());
        for ring in 0..=rings {
            let v = ring as f32 / rings as f32;
            let (sin_polar, cos_polar) = (v * PI).sin_cos();
            for segment in 0..=segments {
                let u = segment as f32 / segments as f32;
                let (sin_around, cos_around) = ((u - 0.5) * 2.0 * PI).sin_cos();
                positions.push([sin_polar * sin_around, -cos_polar, -sin_polar * cos_around]);
                uvs.push([u, v]);
            }
        }
        let indices = wrapped_grid_indices(segments, rings);
        let normals = positions.clone();
        Self::assembled(positions, uvs, normals, indices)
    }

    /// The tube of radius one about the y axis from `y = -0.5` to `0.5`,
    /// open at both ends, with `segments` slices around. The texture wraps
    /// around it once as it does around [`sphere`](Self::sphere): its left
    /// and right edges meet at the back, its top edge is the end at
    /// `y = -0.5`, and its middle faces the viewer.
    ///
    /// ```
    /// use cranpose_ui_graphics::space::{Mesh, Vec3};
    ///
    /// let tube = Mesh::cylinder(24);
    /// let front = tube
    ///     .point_at([0.5, 0.5])
    ///     .expect("the tube covers its texture");
    /// assert!((front - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-3);
    /// ```
    pub fn cylinder(segments: u32) -> Self {
        let segments = segments.max(3);
        let columns = segments + 1;
        let mut positions = Vec::with_capacity((columns * 2) as usize);
        let mut normals = Vec::with_capacity(positions.capacity());
        let mut uvs = Vec::with_capacity(positions.capacity());
        for v in [0.0, 1.0] {
            for segment in 0..=segments {
                let u = segment as f32 / segments as f32;
                let (sin_around, cos_around) = ((u - 0.5) * 2.0 * PI).sin_cos();
                positions.push([sin_around, v - 0.5, -cos_around]);
                normals.push([sin_around, 0.0, -cos_around]);
                uvs.push([u, v]);
            }
        }
        let indices = wrapped_grid_indices(segments, 1);
        Self::assembled(positions, uvs, normals, indices)
    }

    /// A number that no other mesh made in this process has. Renderers keep
    /// a mesh's buffers under it.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Identifies the triangle index buffer this mesh uses. Meshes derived via
    /// [`Self::with_vertices`] share this identifier so renderers can skip
    /// uploading unchanged indices.
    pub fn indices_id(&self) -> u64 {
        self.topology.indices_id
    }

    /// The vertex positions.
    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    /// The vertex normals, one for each position, each of length one.
    pub fn normals(&self) -> &[[f32; 3]] {
        &self.normals
    }

    /// The vertex texture coordinates, one for each position.
    pub fn uvs(&self) -> &[[f32; 2]] {
        &self.topology.uvs
    }

    /// The vertex indices of the triangles' corners, three to a triangle.
    pub fn indices(&self) -> &[u32] {
        &self.topology.indices
    }

    /// The nearest place in front of `origin` where the ray along
    /// `direction` meets a triangle, from either side.
    pub fn cast(&self, origin: Vec3, direction: Vec3) -> Option<MeshHit> {
        let triangles = self.topology.indices.as_chunks::<3>().0;
        if triangles.is_empty() {
            return None;
        }
        let dir_len = direction.length();
        if !dir_len.is_normal() || !ray_hits_bounds(origin, direction, self.bounds()) {
            return None;
        }
        let eps_dir = f64::from(f32::EPSILON * dir_len);
        let eps_dir_sq = eps_dir * eps_dir;
        let mut nearest: Option<(f32, u32, [f32; 3])> = None;
        for (triangle, &[ia, ib, ic]) in (0u32..).zip(triangles) {
            let a = Vec3::from_array(self.positions[ia as usize]);
            let b = Vec3::from_array(self.positions[ib as usize]);
            let c = Vec3::from_array(self.positions[ic as usize]);
            let Some((distance, weights)) = ray_triangle(origin, direction, [a, b, c], eps_dir_sq)
            else {
                continue;
            };
            if nearest.is_some_and(|(best, _, _)| best <= distance) {
                continue;
            }
            nearest = Some((distance, triangle, weights));
        }
        let (distance, triangle, weights) = nearest?;
        Some(MeshHit {
            distance,
            triangle,
            uv: self.uv_at(triangle, weights),
        })
    }

    /// Where the ray meets the plane of `triangle`, as a texture coordinate
    /// carried on from the triangle's corners: it lies outside the triangle
    /// when the ray misses it. `None` when the ray runs along the plane or
    /// meets it behind `origin`, or for a triangle that does not exist.
    pub fn cast_plane(&self, origin: Vec3, direction: Vec3, triangle: u32) -> Option<[f32; 2]> {
        if triangle >= self.triangle_count() {
            return None;
        }
        let [a, b, c] = self.corners(triangle);
        let normal = (b - a).cross(c - a);
        let along = normal.dot(direction);
        if along.abs() <= f32::EPSILON * normal.length() * direction.length() {
            return None;
        }
        let distance = normal.dot(a - origin) / along;
        if distance <= 0.0 {
            return None;
        }
        let point = origin + direction * distance;
        let weights = barycentric(point, [a, b, c], normal)?;
        Some(self.uv_at(triangle, weights))
    }

    /// The position where the texture coordinate `uv` lies on the mesh, from
    /// the first triangle that covers it; `None` when none does.
    pub fn point_at(&self, uv: [f32; 2]) -> Option<Vec3> {
        let mut hits = [None];
        self.points_at(&[uv], &mut hits);
        hits[0]
    }

    /// Writes the mesh position for each texture coordinate in `uvs` into the
    /// matching slot of `out` in one pass over the triangles.
    ///
    /// Slots whose coordinate no triangle covers are set to `None`.
    ///
    /// # Panics
    ///
    /// Panics if `uvs.len() != out.len()`.
    pub fn points_at(&self, uvs: &[[f32; 2]], out: &mut [Option<Vec3>]) {
        assert_eq!(uvs.len(), out.len(), "uv and output lengths must match");
        out.fill(None);
        locate_uv_points(
            &self.topology.uvs,
            &self.topology.indices,
            uvs,
            out,
            |hit| self.eval_uv_probe(hit),
        );
    }

    /// The point of the mesh, placed by `transform`, nearest `point`, with
    /// the texture coordinate there; `None` for a mesh without triangles.
    pub fn nearest(&self, point: Vec3, transform: &Mat4) -> Option<MeshContact> {
        let mut nearest: Option<MeshContact> = None;
        for triangle in 0..self.triangle_count() {
            let corners = self
                .corners(triangle)
                .map(|corner| transform.transform_point(corner));
            let (at, weights) = nearest_on_triangle(point, corners);
            let distance = (point - at).length();
            if nearest.is_some_and(|known| known.distance <= distance) {
                continue;
            }
            nearest = Some(MeshContact {
                point: at,
                distance,
                uv: self.uv_at(triangle, weights),
            });
        }
        nearest
    }

    /// The smallest box along the axes that holds every vertex: its lowest
    /// and highest corners.
    #[inline(never)]
    pub fn bounds(&self) -> (Vec3, Vec3) {
        *self.bounds.get_or_init(|| {
            let (mut lx, mut ly, mut lz) = (f32::INFINITY, f32::INFINITY, f32::INFINITY);
            let (mut hx, mut hy, mut hz) =
                (f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            for &[x, y, z] in &self.positions {
                lx = lx.min(x);
                ly = ly.min(y);
                lz = lz.min(z);
                hx = hx.max(x);
                hy = hy.max(y);
                hz = hz.max(z);
            }
            (Vec3::new(lx, ly, lz), Vec3::new(hx, hy, hz))
        })
    }

    /// The smallest box along the axes that holds the corners of
    /// [`Self::bounds`] that `transform` maps: its lowest and highest
    /// corners.
    #[inline(never)]
    pub fn bounds_in(&self, transform: &Mat4) -> (Vec3, Vec3) {
        let (mesh_low, mesh_high) = self.bounds();
        if transform.is_affine() && finite_bounds(mesh_low, mesh_high) {
            let rows = transform.rows();
            let mut lo = [0.0; 3];
            let mut hi = [0.0; 3];
            for axis in 0..3 {
                (lo[axis], hi[axis]) = affine_row_range(rows[axis], mesh_low, mesh_high);
            }
            return (Vec3::from_array(lo), Vec3::from_array(hi));
        }
        let mut low = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut high = -low;
        for corner in 0..8 {
            let pick = |bit: u32, low: f32, high: f32| if corner & bit == 0 { low } else { high };
            let point = transform.transform_point(Vec3::new(
                pick(1, mesh_low.x, mesh_high.x),
                pick(2, mesh_low.y, mesh_high.y),
                pick(4, mesh_low.z, mesh_high.z),
            ));
            (low, high) = (low.min(point), high.max(point));
        }
        (low, high)
    }

    pub(super) fn z_range_in_product(&self, first: &Mat4, second: &Mat4) -> (f32, f32) {
        if first.is_affine() && second.is_affine() {
            let (mesh_low, mesh_high) = self.bounds();
            if finite_bounds(mesh_low, mesh_high) {
                return affine_row_range(first.product_row(second, 2), mesh_low, mesh_high);
            }
        }
        let (low, high) = self.bounds_in(&first.then(second));
        (low.z, high.z)
    }

    /// The plane that carries texture coordinates onto the mesh, worked out
    /// once: the plane of a flat mesh, or the one that touches a curved mesh
    /// at the texture's middle. `None` when the texture's middle does not lie
    /// on the mesh, or the mesh stretches it to a line there.
    pub fn texture_plane(&self) -> Option<TexturePlane> {
        self.cached_texture_plane().map(|fit| fit.plane)
    }

    /// Returns whether every vertex maps onto a single flat texture plane
    /// without warp or curvature.
    pub fn has_flat_texture_plane(&self) -> bool {
        self.cached_texture_plane().is_some_and(|fit| fit.flat)
    }

    fn cached_texture_plane(&self) -> Option<CachedTexturePlane> {
        *self.texture_plane.get_or_init(|| {
            let probes = self.topology.texture_probes.get_or_init(|| {
                let mut hits = [None; TEXTURE_PROBES.len()];
                locate_uv_points(
                    &self.topology.uvs,
                    &self.topology.indices,
                    &TEXTURE_PROBES,
                    &mut hits,
                    Some,
                );
                hits
            });
            let hits = probes.map(|probe| probe.and_then(|hit| self.eval_uv_probe(hit)));
            flat_texture_plane(&hits)
                .map(|plane| CachedTexturePlane {
                    plane,
                    flat: self.all_vertices_on_plane(plane),
                })
                .or_else(|| {
                    tangent_texture_plane(&hits)
                        .map(|plane| CachedTexturePlane { plane, flat: false })
                })
        })
    }

    fn all_vertices_on_plane(&self, plane: TexturePlane) -> bool {
        let tolerance = flat_plane_tolerance(plane);
        self.positions.len() == self.topology.uvs.len()
            && self
                .positions
                .iter()
                .zip(self.topology.uvs.iter())
                .all(|(&pos, &uv)| (Vec3::from_array(pos) - plane.at(uv)).length() <= tolerance)
    }

    fn eval_uv_probe(&self, hit: UvProbeHit) -> Option<Vec3> {
        let [ia, ib, ic] = hit.corners;
        let [wa, wb, wc] = hit.weights;
        let a = Vec3::from_array(*self.positions.get(ia as usize)?);
        let b = Vec3::from_array(*self.positions.get(ib as usize)?);
        let c = Vec3::from_array(*self.positions.get(ic as usize)?);
        Some(a * wa + b * wb + c * wc)
    }

    fn triangle_count(&self) -> u32 {
        (self.topology.indices.len() / 3) as u32
    }

    fn triangle_indices(&self, triangle: u32) -> [usize; 3] {
        let first = triangle as usize * 3;
        [
            self.topology.indices[first] as usize,
            self.topology.indices[first + 1] as usize,
            self.topology.indices[first + 2] as usize,
        ]
    }

    fn corners(&self, triangle: u32) -> [Vec3; 3] {
        let [a, b, c] = self.triangle_indices(triangle);
        [
            Vec3::from_array(self.positions[a]),
            Vec3::from_array(self.positions[b]),
            Vec3::from_array(self.positions[c]),
        ]
    }

    fn uv_at(&self, triangle: u32, [wa, wb, wc]: [f32; 3]) -> [f32; 2] {
        let [a, b, c] = self
            .triangle_indices(triangle)
            .map(|index| self.topology.uvs[index]);
        [
            a[0] * wa + b[0] * wb + c[0] * wc,
            a[1] * wa + b[1] * wb + c[1] * wc,
        ]
    }

    pub(super) fn assembled(
        positions: Vec<[f32; 3]>,
        uvs: Vec<[f32; 2]>,
        normals: Vec<[f32; 3]>,
        indices: Vec<u32>,
    ) -> Self {
        Self {
            id: NEXT_MESH_ID.fetch_add(1, Ordering::Relaxed),
            positions,
            normals,
            topology: Arc::new(MeshTopology {
                indices_id: NEXT_INDICES_ID.fetch_add(1, Ordering::Relaxed),
                uvs: uvs.into_boxed_slice(),
                indices: indices.into_boxed_slice(),
                texture_probes: OnceLock::new(),
            }),
            texture_edges: TextureEdges::Seams,
            texture_plane: OnceLock::new(),
            bounds: OnceLock::new(),
        }
    }
}

fn locate_uv_points<T>(
    uvs: &[[f32; 2]],
    indices: &[u32],
    queries: &[[f32; 2]],
    hits: &mut [Option<T>],
    mut map: impl FnMut(UvProbeHit) -> Option<T>,
) {
    let mut remaining = queries.len().min(hits.len());
    if remaining == 0 {
        return;
    }
    for &[ia, ib, ic] in indices.as_chunks::<3>().0 {
        let (Some(&[ua, va]), Some(&[ub, vb]), Some(&[uc, vc])) = (
            uvs.get(ia as usize),
            uvs.get(ib as usize),
            uvs.get(ic as usize),
        ) else {
            continue;
        };
        let (v_lo, v_hi) = uv_span(va, vb, vc);
        let (u_lo, u_hi) = uv_span(ua, ub, uc);
        let mut inv_det = 0.0_f32;
        for (slot, &[u, v]) in hits.iter_mut().zip(queries) {
            if slot.is_some() || v < v_lo || v > v_hi || u < u_lo || u > u_hi {
                continue;
            }
            let (du1, dv1, du2, dv2) = (ub - ua, vb - va, uc - ua, vc - va);
            if inv_det == 0.0 {
                let det = du1 * dv2 - dv1 * du2;
                if !(det * det).is_normal() {
                    break;
                }
                inv_det = 1.0 / det;
            }
            let (pu, pv) = (u - ua, v - va);
            let wb = (pu * dv2 - pv * du2) * inv_det;
            let wc = (du1 * pv - dv1 * pu) * inv_det;
            let wa = 1.0 - wb - wc;
            if wa >= -UV_EDGE
                && wb >= -UV_EDGE
                && wc >= -UV_EDGE
                && let Some(value) = map(UvProbeHit {
                    corners: [ia, ib, ic],
                    weights: [wa, wb, wc],
                })
            {
                *slot = Some(value);
                remaining -= 1;
                if remaining == 0 {
                    return;
                }
            }
        }
    }
}

const UV_EDGE: f32 = 1.0e-4;
const TANGENT_STEP: f32 = 1.0 / 64.0;
const TEXTURE_PROBES: [[f32; 2]; 8] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [0.0, 1.0],
    [1.0, 1.0],
    [0.5, 0.5],
    [0.25, 0.75],
    [0.5 + TANGENT_STEP, 0.5],
    [0.5, 0.5 + TANGENT_STEP],
];

fn uv_span(a: f32, b: f32, c: f32) -> (f32, f32) {
    let lo = a.min(b).min(c);
    let hi = a.max(b).max(c);
    let pad = (hi - lo) * (4.0 * UV_EDGE) + UV_EDGE;
    (lo - pad, hi + pad)
}

fn finite_bounds(low: Vec3, high: Vec3) -> bool {
    low.x.is_finite()
        && low.y.is_finite()
        && low.z.is_finite()
        && high.x.is_finite()
        && high.y.is_finite()
        && high.z.is_finite()
}

#[inline(never)]
fn affine_row_range(row: [f32; 4], low: Vec3, high: Vec3) -> (f32, f32) {
    let (lx, hx) = if row[0] >= 0.0 {
        (low.x, high.x)
    } else {
        (high.x, low.x)
    };
    let (ly, hy) = if row[1] >= 0.0 {
        (low.y, high.y)
    } else {
        (high.y, low.y)
    };
    let (lz, hz) = if row[2] >= 0.0 {
        (low.z, high.z)
    } else {
        (high.z, low.z)
    };
    let lo = row[0] * lx + row[1] * ly + row[2] * lz + row[3];
    let hi = row[0] * hx + row[1] * hy + row[2] * hz + row[3];
    (lo, hi)
}

fn flat_plane_tolerance(plane: TexturePlane) -> f32 {
    1.0e-3 * (plane.u_axis.length() + plane.v_axis.length())
}

fn flat_texture_plane(hits: &[Option<Vec3>; 8]) -> Option<TexturePlane> {
    let origin = hits[0]?;
    let u_axis = hits[1]? - origin;
    let v_axis = hits[2]? - origin;
    let plane = TexturePlane {
        origin,
        u_axis,
        v_axis,
    };
    let tolerance = flat_plane_tolerance(plane);
    let checks = [
        (hits[3], [1.0, 1.0]),
        (hits[4], [0.5, 0.5]),
        (hits[5], [0.25, 0.75]),
    ];
    let lies_flat = checks
        .iter()
        .all(|&(hit, uv)| hit.is_some_and(|point| (point - plane.at(uv)).length() <= tolerance));
    (lies_flat && u_axis.cross(v_axis).length() > tolerance * tolerance).then_some(plane)
}

fn tangent_texture_plane(hits: &[Option<Vec3>; 8]) -> Option<TexturePlane> {
    let middle = hits[4]?;
    let u_axis = (hits[6]? - middle) * (1.0 / TANGENT_STEP);
    let v_axis = (hits[7]? - middle) * (1.0 / TANGENT_STEP);
    (u_axis.cross(v_axis).length() > f32::EPSILON).then(|| TexturePlane {
        origin: middle - u_axis * 0.5 - v_axis * 0.5,
        u_axis,
        v_axis,
    })
}

impl TexturePlane {
    /// Where `uv` lies in the plane.
    pub fn at(&self, [u, v]: [f32; 2]) -> Vec3 {
        self.origin + self.u_axis * u + self.v_axis * v
    }
}

#[derive(Default)]
struct MeshParts {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl MeshParts {
    /// A square face with the texture's top left corner at `top_left`, its
    /// x along `right` and its y along `down`, facing the side from which
    /// `right` turns clockwise into `down`.
    fn quad(&mut self, top_left: Vec3, right: Vec3, down: Vec3) {
        let base = self.positions.len() as u32;
        let normal = down.cross(right).normalized().unwrap_or(Vec3::ZERO);
        for (corner, uv) in [
            (top_left, [0.0, 0.0]),
            (top_left + right, [1.0, 0.0]),
            (top_left + down, [0.0, 1.0]),
            (top_left + right + down, [1.0, 1.0]),
        ] {
            self.positions.push(corner.to_array());
            self.normals.push(normal.to_array());
            self.uvs.push(uv);
        }
        self.indices
            .extend([base, base + 1, base + 2, base + 2, base + 1, base + 3]);
    }

    fn into_mesh(self) -> Mesh {
        Mesh::assembled(self.positions, self.uvs, self.normals, self.indices)
    }
}

/// Normals that follow the triangles around each vertex, weighted by their
/// areas.
pub(super) fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut sums = vec![Vec3::ZERO; positions.len()];
    for triangle in indices.as_chunks::<3>().0 {
        let corner = |index: u32| Vec3::from_array(positions[index as usize]);
        let (a, b, c) = (
            corner(triangle[0]),
            corner(triangle[1]),
            corner(triangle[2]),
        );
        let face = (b - a).cross(c - a);
        for &index in triangle {
            sums[index as usize] = sums[index as usize] + face;
        }
    }
    sums.into_iter()
        .map(|sum| {
            sum.normalized()
                .unwrap_or(Vec3::new(0.0, 0.0, -1.0))
                .to_array()
        })
        .collect()
}

// The triangles of a grid of `rows + 1` rows of `segments + 1` vertices
// that wraps around an axis: two to each cell, the first column repeated
// as the last so the texture's seam has vertices of its own on each side.
fn wrapped_grid_indices(segments: u32, rows: u32) -> Vec<u32> {
    let columns = segments + 1;
    let mut indices = Vec::with_capacity((segments * rows * 6) as usize);
    for row in 0..rows {
        for segment in 0..segments {
            let top_left = row * columns + segment;
            let bottom_left = top_left + columns;
            indices.extend([
                top_left,
                top_left + 1,
                bottom_left,
                bottom_left,
                top_left + 1,
                bottom_left + 1,
            ]);
        }
    }
    indices
}

// Whether the ray in front of `origin` along `direction` meets the axis-aligned box `(low, high)`,
// padded slightly so flat planes and edge hits are not dropped by rounding.
fn ray_hits_bounds(origin: Vec3, direction: Vec3, (low, high): (Vec3, Vec3)) -> bool {
    const SLACK: f32 = 1.0e-4;
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    for (o, d, lo, hi) in [
        (origin.x, direction.x, low.x - SLACK, high.x + SLACK),
        (origin.y, direction.y, low.y - SLACK, high.y + SLACK),
        (origin.z, direction.z, low.z - SLACK, high.z + SLACK),
    ] {
        let inv = 1.0 / d;
        if !inv.is_finite() {
            if o < lo || o > hi {
                return false;
            }
            continue;
        }
        let (t0, t1) = ((lo - o) * inv, (hi - o) * inv);
        near = near.max(t0.min(t1));
        far = far.min(t0.max(t1));
        if far < near {
            return false;
        }
    }
    far > 0.0
}

// Where the ray meets the triangle, from either side: the distance along
// `direction` and the corners' weights at the hit.
fn ray_triangle(
    origin: Vec3,
    direction: Vec3,
    [a, b, c]: [Vec3; 3],
    eps_dir_sq: f64,
) -> Option<(f32, [f32; 3])> {
    let (edge_b, edge_c) = (b - a, c - a);
    let p = direction.cross(edge_c);
    let determinant = edge_b.dot(p);
    let det = f64::from(determinant);
    if det * det <= eps_dir_sq * f64::from(edge_b.dot(edge_b)) * f64::from(edge_c.dot(edge_c)) {
        return None;
    }
    let inverse = 1.0 / determinant;
    let offset = origin - a;
    let wb = offset.dot(p) * inverse;
    if !(0.0..=1.0).contains(&wb) {
        return None;
    }
    let q = offset.cross(edge_b);
    let wc = direction.dot(q) * inverse;
    if wc < 0.0 || wb + wc > 1.0 {
        return None;
    }
    let distance = edge_c.dot(q) * inverse;
    (distance > 0.0).then_some((distance, [1.0 - wb - wc, wb, wc]))
}

/// The point of the triangle nearest `point`, and the weights of its corners
/// there, by the regions of the triangle's corners and edges (Ericson, Real-
/// Time Collision Detection, 5.1.5).
fn nearest_on_triangle(point: Vec3, [a, b, c]: [Vec3; 3]) -> (Vec3, [f32; 3]) {
    let (ab, ac) = (b - a, c - a);
    let (d1, d2) = (ab.dot(point - a), ac.dot(point - a));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let (d3, d4) = (ab.dot(point - b), ac.dot(point - b));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }
    let (d5, d6) = (ab.dot(point - c), ac.dot(point - c));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }
    let total = va + vb + vc;
    if !total.is_normal() {
        return (a, [1.0, 0.0, 0.0]);
    }
    let (v, w) = (vb / total, vc / total);
    (a + ab * v + ac * w, [1.0 - v - w, v, w])
}

/// The weights of the triangle's corners at `point`, which lies in its
/// plane; `normal` is the plane's. `None` for a triangle with no area.
fn barycentric(point: Vec3, [a, b, c]: [Vec3; 3], normal: Vec3) -> Option<[f32; 3]> {
    let area = normal.dot(normal);
    if !area.is_normal() {
        return None;
    }
    let wb = normal.dot((point - a).cross(c - a)) / area;
    let wc = normal.dot((b - a).cross(point - a)) / area;
    Some([1.0 - wb - wc, wb, wc])
}
