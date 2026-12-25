// The triangle strips of a pass's records.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::ShapeRecordBody;

use super::{
    clip::{Beyond, TriangleCutter},
    placement::{MeshPlacement, MeshRecords, MeshTarget, Point},
    record::Record,
    record_vertices::RecordVertices,
    rounded_ring::CornerArcs,
    shade::Shade,
    slice::PathFill,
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

// The index that ends a triangle strip; the next index starts another.
pub(super) const RESTART: u16 = u16::MAX;

// The index of the vertex `point` after the one at `base`, in a chunk with
// room for both.
pub(super) fn index_after(base: u16, point: usize) -> u16 {
    base + point as u16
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
pub(crate) struct MeshBuilder {
    pub(super) vertices: Vec<MeshVertex>,
    pub(super) indices: Vec<u16>,
    chunks: Vec<MeshChunk>,
    // What cuts a triangle to a clip rect, and the sides of the clip that
    // each point of the record lies beyond.
    pub(super) cutter: TriangleCutter,
    pub(super) beyond: Vec<Beyond>,
    pub(super) arcs: CornerArcs,
    // The rings of the record being laid out.
    pub(super) points: Vec<Point>,
    pub(super) rings: Vec<RingSpan>,
    // Whether a record laid out since the draw began shows what lies below.
    pub(super) translucent: bool,
}

// The triangles of one draw's records.
pub(crate) struct LaidDraw {
    pub(crate) indices: Range<u32>,
    pub(crate) opaque: bool,
}

// A ring among a record's points, all at one coverage.
#[derive(Clone, Copy, Debug)]
pub(super) struct RingSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) coverage: f32,
}

impl RingSpan {
    fn len(&self) -> usize {
        self.end - self.start
    }
}

// How a record's rings make triangles: a ring's convex inside, or the band
// between two rings of as many points, closed or open.
#[derive(Clone, Copy, Debug)]
pub(super) enum Join {
    Fan(usize),
    Strip(usize, usize, bool),
}

impl Join {
    // Calls `emit` with the join's triangle strip, as indices into the
    // record's points: a convex ring zigzags from its first corner across
    // to its last, a band alternates between its rings.
    pub(super) fn strip(self, rings: &[RingSpan], mut emit: impl FnMut(usize)) {
        match self {
            Self::Fan(index) => {
                let ring = &rings[index];
                zigzag(ring.len(), |corner| emit(ring.start + corner));
            }
            Self::Strip(a, b, closed) => {
                let (a, b) = (&rings[a], &rings[b]);
                let count = a.len().min(b.len());
                for step in 0..count {
                    emit(a.start + step);
                    emit(b.start + step);
                }
                if closed && count > 0 {
                    emit(a.start);
                    emit(b.start);
                }
            }
        }
    }

    // The points of the strip [`Self::strip`] gives, at most.
    pub(super) fn points(self, rings: &[RingSpan]) -> usize {
        match self {
            Self::Fan(ring) => rings[ring].len(),
            Self::Strip(a, b, _) => 2 * (rings[a].len().min(rings[b].len()) + 1),
        }
    }

    // Calls `emit` with each triangle of the strip [`Self::strip`] gives.
    pub(super) fn triangles(self, rings: &[RingSpan], mut emit: impl FnMut([usize; 3])) {
        let mut last = [0usize; 2];
        let mut seen = 0usize;
        self.strip(rings, |point| {
            if seen >= 2 {
                emit([last[0], last[1], point]);
            }
            last = [last[1], point];
            seen += 1;
        });
    }
}

// Calls `emit` with the corners of a convex polygon of `count` corners in
// the order of a triangle strip that covers it: from the first, across to
// the last, and on, inward from both ends.
pub(super) fn zigzag(count: usize, mut emit: impl FnMut(usize)) {
    let (mut low, mut high) = (0, count);
    while low < high {
        emit(low);
        low += 1;
        if low < high {
            high -= 1;
            emit(high);
        }
    }
}

impl MeshBuilder {
    pub(crate) fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.chunks.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub(crate) fn vertices(&self) -> &[MeshVertex] {
        &self.vertices
    }

    // The indices, an even number of them, so their bytes fill whole
    // words.
    pub(crate) fn indices(&self) -> &[u16] {
        &self.indices
    }

    pub(crate) fn chunks(&self) -> &[MeshChunk] {
        &self.chunks
    }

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

    // Appends the triangles of `records` from `tables`, each placed by
    // `placement`, and returns the range of indices that draws them.
    pub(crate) fn push_records(
        &mut self,
        tables: MeshRecords<'_>,
        records: Range<u32>,
        placement: impl Fn(&ShapeRecordBody) -> Option<MeshPlacement>,
        target: MeshTarget,
    ) -> LaidDraw {
        let start = self.indices.len() as u32;
        self.translucent = false;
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
                let mut laid = 0;
                while laid < run.len() {
                    // The slices of one path fill share its shade.
                    let alike = PathFill::slices(&run[laid..], &curves[laid..]).max(1);
                    let shade = Shade::of(&run[laid], &curves[laid], &placement, tables);
                    let mut record = Record {
                        builder: self,
                        placement: &placement,
                        vertices: RecordVertices::new(
                            shade,
                            &placement,
                            target,
                            target.depth(index + laid),
                        ),
                        side: None,
                    };
                    for offset in laid..laid + alike {
                        record.vertices.depth = target.depth(index + offset);
                        record.push(&run[offset], &curves[offset]);
                    }
                    laid += alike;
                }
            }
            index += run.len();
        }
        if self.indices.len() % 2 == 1 {
            self.indices.push(RESTART);
        }
        LaidDraw {
            indices: start..self.indices.len() as u32,
            opaque: !self.translucent,
        }
    }
}
