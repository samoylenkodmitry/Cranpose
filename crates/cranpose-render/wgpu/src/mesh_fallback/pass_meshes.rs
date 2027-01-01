// What a pass draws in place of the shape pipelines that still compile.

use std::ops::Range;

use super::builder::{MeshBuilder, MeshChunk, MeshVertex};
use crate::frame_graph::BufferUpload;

// A pass's fallback triangles and, for each of its run draws, the indices
// that draw it while its shape pipeline compiles.
#[derive(Default)]
pub(crate) struct PassMeshes {
    pub(crate) builder: MeshBuilder,
    // By run draw, as the pass's run draws hold them, up to the last
    // that takes a range.
    pub(crate) ranges: Vec<Option<Range<u32>>>,
    // Whether a pass of the current frame drew fallback triangles.
    drew: bool,
}

impl PassMeshes {
    pub(crate) fn clear(&mut self) {
        self.builder.clear();
        self.ranges.clear();
    }

    // Opens a frame. The triangles draw only while shape pipelines
    // compile, so the storage a frame without any leaves is freed: a
    // launch grows it to megabytes.
    pub(crate) fn begin_frame(&mut self) {
        if !std::mem::take(&mut self.drew) {
            *self = Self::default();
        }
    }

    // Records that the run draw at `draw` draws the fallback `indices`.
    pub(crate) fn set(&mut self, draw: usize, indices: Range<u32>) {
        self.drew = true;
        if self.ranges.len() <= draw {
            self.ranges.resize(draw + 1, None);
        }
        self.ranges[draw] = Some(indices);
    }
}

// The buffers a pass's fallback triangles draw from.
pub(crate) struct MeshBuffers {
    pub(crate) vertices: BufferUpload,
    pub(crate) indices: BufferUpload,
}

// What a batch's run draws draw with while their pipelines compile: the
// index range of each, as the batch holds its draws, the pass's chunks
// and the buffers.
#[derive(Clone, Copy)]
pub(crate) struct RunMeshes<'a> {
    pub(crate) ranges: &'a [Option<Range<u32>>],
    pub(crate) chunks: &'a [MeshChunk],
    pub(crate) buffers: &'a MeshBuffers,
}

impl RunMeshes<'_> {
    // The ranges of the draws in `draws` of those these hold; draws past
    // the last that takes a range take none.
    pub(crate) fn of(self, draws: Range<usize>) -> Self {
        let end = draws.end.min(self.ranges.len());
        Self {
            ranges: self.ranges.get(draws.start..end).unwrap_or_default(),
            ..self
        }
    }

    // Draws the indices in `range` into `pass`, which has the fallback
    // pipeline set: one draw for each chunk the range reaches, with the
    // vertices bound from the chunk's first.
    pub(crate) fn draw(&self, pass: &mut crate::draw_pass::TrackedPass<'_, '_>, range: Range<u32>) {
        pass.set_index_buffer(self.buffers.indices.slice(), wgpu::IndexFormat::Uint16);
        for (position, chunk) in self.chunks.iter().enumerate() {
            let end = self
                .chunks
                .get(position + 1)
                .map_or(u32::MAX, |next| next.first_index);
            let drawn = range.start.max(chunk.first_index)..range.end.min(end);
            if drawn.is_empty() {
                continue;
            }
            let vertices = &self.buffers.vertices;
            let from = u64::from(chunk.first_vertex) * size_of::<MeshVertex>() as u64;
            pass.set_vertex_buffer(
                0,
                vertices
                    .buffer
                    .slice(vertices.offset + from..vertices.offset + vertices.len),
            );
            pass.draw_indexed(drawn, 0, 0..1);
        }
    }
}
