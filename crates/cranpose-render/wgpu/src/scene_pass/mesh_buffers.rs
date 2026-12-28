use std::sync::{Arc, Weak};

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::space::Mesh;

use crate::{
    frame_graph::{FrameCommandRecorder, FrameCommandStats},
    idle_pool::{FrameScratch, IdlePool},
};

// The meshes no frame draws now whose buffers wait for a mesh that comes back
// or for a new shape that fits them. A mesh that the last frame drew counts
// for nothing here: a scene of any size keeps all of its buffers.
pub(super) const IDLE_MESHES: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct SceneVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}

/// One mesh's vertices and indices on the GPU.
#[derive(Clone)]
pub(crate) struct SceneMeshBuffers {
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    pub(crate) index_count: u32,
}

/// The buffers of a mesh a recent frame drew, and the mesh while anyone
/// still holds it. A mesh nobody holds is never drawn again, so its buffers
/// take the next mesh that fits them: a shape that changes every frame
/// keeps writing into the same buffers.
pub(super) struct KeptMesh {
    id: u64,
    indices_id: u64,
    mesh: Weak<Mesh>,
    buffers: SceneMeshBuffers,
}

/// The buffers of `mesh` among `meshes`, staged through `recorder` the
/// first time a frame draws it (see [`super::ScenePass::mesh_buffers`]).
pub(super) fn kept_mesh_buffers(
    meshes: &mut IdlePool<KeptMesh>,
    scratch_vertices: &mut FrameScratch<SceneVertex>,
    (device, recorder): (&wgpu::Device, &mut impl FrameCommandRecorder),
    mesh: &Arc<Mesh>,
) -> (SceneMeshBuffers, FrameCommandStats) {
    let id = mesh.id();
    let indices_id = mesh.indices_id();
    let mut stats = FrameCommandStats::default();
    let buffers = match meshes.take(|kept| kept.id == id) {
        Some(kept) => kept.buffers,
        None => {
            fill_scene_vertices(mesh, scratch_vertices);
            let vertices: &[u8] = bytemuck::cast_slice(scratch_vertices);
            let indices: &[u8] = bytemuck::cast_slice(mesh.indices());
            let index_count = mesh.indices().len() as u32;
            let fits = |kept: &KeptMesh| {
                kept.mesh.strong_count() == 0
                    && kept.buffers.vertices.size() >= vertices.len() as u64
                    && kept.buffers.indices.size() >= indices.len() as u64
            };
            let same_indices = meshes.take(|kept| {
                kept.indices_id == indices_id
                    && kept.buffers.index_count == index_count
                    && fits(kept)
            });
            let (vertex_buffer, index_buffer, upload_indices) = match same_indices {
                Some(kept) => (kept.buffers.vertices, kept.buffers.indices, false),
                None => match meshes.take(fits) {
                    Some(kept) => (kept.buffers.vertices, kept.buffers.indices, true),
                    None => (
                        mesh_buffer(
                            device,
                            "Scene Mesh Vertices",
                            wgpu::BufferUsages::VERTEX,
                            vertices,
                        ),
                        mesh_buffer(
                            device,
                            "Scene Mesh Indices",
                            wgpu::BufferUsages::INDEX,
                            indices,
                        ),
                        true,
                    ),
                },
            };
            stats += recorder.stage_buffer_copy(device, &vertex_buffer, 0, vertices);
            if upload_indices {
                stats += recorder.stage_buffer_copy(device, &index_buffer, 0, indices);
            }
            SceneMeshBuffers {
                vertices: vertex_buffer,
                indices: index_buffer,
                index_count,
            }
        }
    };
    meshes.put(
        KeptMesh {
            id,
            indices_id,
            mesh: Arc::downgrade(mesh),
            buffers: buffers.clone(),
        },
        usize::MAX,
        u64::MAX,
        |_| 0,
    );
    (buffers, stats)
}

/// `mesh`'s vertices as the pipelines read them.
fn fill_scene_vertices(mesh: &Mesh, out: &mut FrameScratch<SceneVertex>) {
    out.clear();
    out.extend(
        mesh.positions()
            .iter()
            .zip(mesh.normals())
            .zip(mesh.uvs())
            .map(|((&position, &normal), &uv)| SceneVertex {
                position,
                normal,
                uv,
            }),
    );
}

/// A buffer of `usage` with room for `bytes` and, rounded up to a power of
/// two, for the next shape of a mesh that changes.
fn mesh_buffer(
    device: &wgpu::Device,
    label: &'static str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (bytes.len() as u64).next_power_of_two().max(256),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
