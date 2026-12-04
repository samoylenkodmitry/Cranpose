// The index lists of the meshes whose points lie in a grid, row by row,
// and shared recycling of deforming mesh vertex buffers.

use std::sync::Arc;

use cranpose_ui::space::Mesh;

use super::whole;

const MAX_RECYCLED_MESHES: usize = 3;

pub(super) type VertexBuffers = (Vec<[f32; 3]>, Vec<[f32; 3]>);

pub(super) fn reclaim_vertices(recycled: &mut Vec<Arc<Mesh>>) -> Option<VertexBuffers> {
    let index = recycled
        .iter()
        .position(|mesh| Arc::strong_count(mesh) == 1)?;
    Arc::try_unwrap(recycled.swap_remove(index))
        .ok()
        .map(Mesh::into_vertices)
}

pub(super) fn retain_mesh(recycled: &mut Vec<Arc<Mesh>>, mesh: &Arc<Mesh>) {
    if recycled.len() < MAX_RECYCLED_MESHES {
        recycled.push(Arc::clone(mesh));
    }
}

// The triangles of a grid of `columns` by `rows` points. Each cell takes
// the top left, bottom left and top right corners, then the top right,
// bottom left and bottom right corners.
pub(super) fn quads(columns: usize, rows: usize) -> Vec<u32> {
    let stride = whole::narrow(columns);
    let mut indices = Vec::with_capacity((columns - 1) * (rows - 1) * 6);
    for row in 0..whole::narrow(rows - 1) {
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
