use std::sync::{Arc, Weak};

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::space::Mesh;

use crate::{
    frame_graph::{FrameCommandRecorder, FrameCommandStats},
    idle_pool::{FrameScratch, IDLE_FRAMES},
};

// The meshes no frame draws now whose buffers wait for a mesh that comes back
// or for a new shape that fits them. A mesh that the last frame drew counts
// for nothing here: a scene of any size keeps all of its buffers.
const IDLE_MESHES: usize = 64;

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
struct KeptMesh {
    id: u64,
    indices_id: u64,
    mesh: Weak<Mesh>,
    buffers: SceneMeshBuffers,
    // The frame that last drew it.
    drawn: u64,
}

// The buffers of the meshes that recent frames drew. Each stays in its place, because a frame
// draws the meshes in the order of the last one: the search for a mesh starts where the one before
// it was found.
#[derive(Default)]
pub(super) struct KeptMeshes {
    kept: Vec<KeptMesh>,
    found: usize,
    frame: u64,
}

impl KeptMeshes {
    fn find(&mut self, matches: impl Fn(&KeptMesh) -> bool) -> Option<usize> {
        let (before, after) = self.kept.split_at(self.found);
        let index = match after.iter().position(&matches) {
            Some(index) => self.found + index,
            None => before.iter().position(&matches)?,
        };
        self.found = index;
        Some(index)
    }

    // Ends a frame. It drops the meshes that no frame has drawn for `IDLE_FRAMES`, and the first
    // of those that this frame did not draw while they are more than `IDLE_MESHES`.
    pub(super) fn end_frame(&mut self) {
        if self.kept.is_empty() {
            return;
        }
        let frame = self.frame;
        let idle = self.kept.iter().filter(|kept| kept.drawn != frame).count();
        if idle > 0 {
            let mut excess = idle.saturating_sub(IDLE_MESHES);
            self.kept.retain(|kept| {
                let drops =
                    kept.drawn != frame && (excess > 0 || kept.drawn + IDLE_FRAMES <= frame);
                excess = excess.saturating_sub(usize::from(drops));
                !drops
            });
        }
        self.found = 0;
        self.frame += 1;
    }
}

/// The buffers of `mesh` among `meshes`, staged through `recorder` the
/// first time a frame draws it (see [`super::ScenePass::mesh_buffers`]).
pub(super) fn kept_mesh_buffers(
    meshes: &mut KeptMeshes,
    scratch_vertices: &mut FrameScratch<SceneVertex>,
    (device, recorder): (&wgpu::Device, &mut impl FrameCommandRecorder),
    mesh: &Arc<Mesh>,
) -> (SceneMeshBuffers, FrameCommandStats) {
    let id = mesh.id();
    let indices_id = mesh.indices_id();
    let mut stats = FrameCommandStats::default();
    if let Some(index) = meshes.find(|kept| kept.id == id) {
        let kept = &mut meshes.kept[index];
        kept.drawn = meshes.frame;
        return (kept.buffers.clone(), stats);
    }
    fill_scene_vertices(mesh, scratch_vertices);
    let vertices: &[u8] = bytemuck::cast_slice(scratch_vertices);
    let indices: &[u8] = bytemuck::cast_slice(mesh.indices());
    let index_count = mesh.indices().len() as u32;
    let fits = |kept: &KeptMesh| {
        kept.mesh.strong_count() == 0
            && kept.buffers.vertices.size() >= vertices.len() as u64
            && kept.buffers.indices.size() >= indices.len() as u64
    };
    let same_indices = |kept: &KeptMesh| {
        kept.indices_id == indices_id && kept.buffers.index_count == index_count && fits(kept)
    };
    let (free, upload_indices) = match meshes.find(same_indices) {
        Some(index) => (Some(index), false),
        None => (meshes.find(fits), true),
    };
    let (vertex_buffer, index_buffer) = match free {
        Some(index) => {
            let buffers = &meshes.kept[index].buffers;
            (buffers.vertices.clone(), buffers.indices.clone())
        }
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
        ),
    };
    stats += recorder.stage_buffer_copy(device, &vertex_buffer, 0, vertices);
    if upload_indices {
        stats += recorder.stage_buffer_copy(device, &index_buffer, 0, indices);
    }
    let buffers = SceneMeshBuffers {
        vertices: vertex_buffer,
        indices: index_buffer,
        index_count,
    };
    let kept = KeptMesh {
        id,
        indices_id,
        mesh: Arc::downgrade(mesh),
        buffers: buffers.clone(),
        drawn: meshes.frame,
    };
    match free {
        Some(index) => meshes.kept[index] = kept,
        None => meshes.kept.push(kept),
    }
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
