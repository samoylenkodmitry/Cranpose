// The triangle strips of a pass's records.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{ShapeRecordBody, slices_of};

use super::{
    laid_shapes::LaidShapes,
    placement::{MeshPlacement, MeshRecords, MeshTarget, record_edges},
    record::Record,
    record_vertices::RecordVertices,
    shade::Shade,
    slice::{CUT_SLICE_STRIPS, SLICE_ENDS, slice_corners},
    strips::{RESTART, Strips},
};

// One corner of a fallback triangle: its clip position and depth, and its
// premultiplied colour in the 8 bits a channel of the target keeps. A
// launch's first frames draw every shape this way, and the gauntlet's
// largest pass at tier 12 laid out 186,000 corners: the frame upload rings
// grew to hold them, and a Mali driver counts such a peak for the rest of a
// run. At 16 bytes a corner instead of 32, with the triangles' storage freed
// once a frame draws none, a first start of the gauntlet on a Mate 20 X
// held 168 MB instead of 176 (eight launches each; second starts, which
// draw no fallback, unchanged).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct MeshVertex {
    pub(super) position: [f32; 3],
    pub(super) color: [u8; 4],
}

// The vertices one run of indices reaches past its first: those a 16-bit
// index other than [`RESTART`] names.
const CHUNK_VERTICES: usize = RESTART as usize;

// A run of a pass's indices that count from one of its vertices: the
// vertex buffer binds from that vertex while they draw.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshChunk {
    pub(super) first_index: u32,
    pub(super) first_vertex: u32,
}

// The fallback triangles of one pass, as triangle strips of 16-bit
// indices, each strip ended by [`RESTART`]: a band between two rings takes
// two indices a step and a convex ring one a corner, where separate
// triangles of 32-bit indices took 24 and 12 bytes. A sharp corner takes
// one point. The gauntlet's first frames at tier 12 drew up to 135,000
// corners in one pass, uploaded each frame while the shape pipelines
// compile; with strips a first start on a Mate 20 X held 166.7 MB instead
// of 171.5 (four launches each).
#[derive(Default)]
pub(super) struct Mesh {
    pub(super) vertices: Vec<MeshVertex>,
    pub(super) indices: Vec<u16>,
    chunks: Vec<MeshChunk>,
    // Whether a record laid since the draw began shows what lies below.
    pub(super) translucent: bool,
}

impl Mesh {
    // Readies the indices of `count` more vertices: in the open chunk
    // while its indices reach them, else in a new chunk from the next
    // vertex.
    pub(super) fn reserve(&mut self, count: usize) {
        let first = self.chunks.last().map(|chunk| chunk.first_vertex as usize);
        if first.is_none_or(|first| self.vertices.len() + count - first > CHUNK_VERTICES) {
            self.chunks.push(MeshChunk {
                first_index: self.indices.len() as u32,
                first_vertex: self.vertices.len() as u32,
            });
        }
    }

    // The index of the next vertex in the open chunk.
    pub(super) fn next_index(&self) -> u16 {
        let first = self.chunks.last().map_or(0, |chunk| chunk.first_vertex);
        (self.vertices.len() as u32 - first) as u16
    }
}

// The corners of a path fill's slices that are laid at a time.
const MOST_SLICE_CORNERS: usize = 4096;

// Lays out the records of a pass's draws.
#[derive(Default)]
pub(crate) struct MeshBuilder {
    mesh: Mesh,
    // The record being laid out.
    strips: Strips,
    shapes: LaidShapes,
}

// The triangles of one draw's records.
pub(crate) struct LaidDraw {
    pub(crate) indices: Range<u32>,
    pub(crate) opaque: bool,
}

impl MeshBuilder {
    pub(crate) fn clear(&mut self) {
        self.mesh.vertices.clear();
        self.mesh.indices.clear();
        self.mesh.chunks.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.mesh.indices.is_empty()
    }

    pub(crate) fn vertices(&self) -> &[MeshVertex] {
        &self.mesh.vertices
    }

    // The indices, an even number of them, so their bytes fill whole
    // words.
    pub(crate) fn indices(&self) -> &[u16] {
        &self.mesh.indices
    }

    pub(crate) fn chunks(&self) -> &[MeshChunk] {
        &self.mesh.chunks
    }

    // Appends the triangles of `records` from `tables`, each placed by
    // `placement`, and returns the range of indices that draws them.
    pub(crate) fn push_records(
        &mut self,
        tables: MeshRecords<'_>,
        records: Range<u32>,
        placement: impl Fn(&ShapeRecordBody) -> Option<MeshPlacement>,
        target: MeshTarget,
    ) -> LaidDraw {
        let Self {
            mesh,
            strips,
            shapes,
        } = self;
        let start = mesh.indices.len() as u32;
        mesh.translucent = false;
        let first = records.start as usize;
        let end = (records.end as usize)
            .min(tables.bodies.len())
            .min(tables.curves.len());
        let bodies = tables.bodies.get(first..end).unwrap_or_default();
        let mut index = first;
        // Records come in runs of one placement.
        for run in bodies.chunk_by(|body, next| body.placement == next.placement) {
            let curves = &tables.curves[index..index + run.len()];
            if let Some(placement) = placement(&run[0]) {
                let mut vertices = RecordVertices::new(&placement, target);
                for (record, (body, curve)) in (index..).zip(run.iter().zip(curves)) {
                    let edges = record_edges(body, &placement);
                    vertices.start(Shade::of(body, &placement, tables));
                    let depth = target.depth(record);
                    if !body.is_path() {
                        let record = Record {
                            body,
                            curve,
                            placement: &placement,
                            edges,
                            depth,
                        };
                        match record.shape() {
                            Some(shape) if vertices.holds(record.bounds()) => {
                                let laid = shapes.of(shape, &record, strips);
                                vertices.move_to([edges[0], edges[1], depth]);
                                vertices.lay_whole(&laid.corners, &laid.indices, mesh);
                            }
                            _ => {
                                strips.clear();
                                record.lay(strips);
                                vertices.lay(&strips.corners, &strips.indices, mesh);
                            }
                        }
                        continue;
                    }
                    strips.clear();
                    let sides = tables.sides.get(body.path_sides()).unwrap_or_default();
                    for slice in slices_of(sides) {
                        let corners = slice_corners(&slice, &placement, depth);
                        let whole = vertices.shows(&SLICE_ENDS.map(|corner| corners[corner]));
                        if !whole || strips.corners.len() >= MOST_SLICE_CORNERS {
                            vertices.lay_whole(&strips.corners, &strips.indices, mesh);
                            strips.clear();
                        }
                        if whole {
                            strips.add_slice(&corners);
                        } else {
                            vertices.lay(&corners, &CUT_SLICE_STRIPS, mesh);
                        }
                    }
                    vertices.lay_whole(&strips.corners, &strips.indices, mesh);
                }
            }
            index += run.len();
        }
        if mesh.indices.len() % 2 == 1 {
            mesh.indices.push(RESTART);
        }
        LaidDraw {
            indices: start..mesh.indices.len() as u32,
            opaque: !mesh.translucent,
        }
    }
}
