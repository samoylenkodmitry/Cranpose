// What a reader sees of a shape item.

use std::{ops::Range, sync::Arc};

use cranpose_ui_graphics::{DrawPrimitive, Rect, ShapeRecorder};

use super::shape_chunks::{ShapeChunks, ShapeRun};

/// A shape item as a reader sees it: shapes recorded into a chunk that
/// other items share.
#[derive(Clone, Copy)]
pub struct ShapeRef<'a> {
    pub(super) run: &'a ShapeRun,
    pub(super) chunks: &'a ShapeChunks,
}

/// The shapes of an item where they were recorded.
pub struct RecordedShapes<'a> {
    /// The recorder of the chunk the shapes sit in, which a packet leases.
    pub recorder: &'a Arc<ShapeRecorder>,
    /// The segments of the chunk the shapes take.
    pub segments: Range<u32>,
    /// How many shapes the item draws.
    pub count: u32,
    /// The rect the item's pixels lie within, in its record's space.
    pub coverage: Rect,
}

impl<'a> ShapeRef<'a> {
    /// The shapes the item draws, `None` for an item that draws nothing.
    #[inline]
    pub fn recorded(self) -> Option<RecordedShapes<'a>> {
        self.chunks.recorded(self.run)
    }

    /// The rect the item's pixels lie within, in its record's space; `None`
    /// for an item that draws nothing.
    #[inline]
    pub fn coverage(self) -> Option<Rect> {
        self.chunks.draws(self.run).then_some(self.run.coverage)
    }

    /// A hash of what the item draws, which the other items of its chunk
    /// leave alone.
    #[inline]
    pub fn print(self) -> u64 {
        self.run.print
    }

    /// The primitives the item draws, in order.
    pub fn primitives(self) -> impl Iterator<Item = DrawPrimitive> + 'a {
        self.recorded()
            .into_iter()
            .flat_map(|shapes| shapes.recorder.shape_primitives_in(&shapes.segments))
    }

    /// Runs `visit` on what [`Self::primitives`] yields, without the
    /// iterator's step between segments.
    pub fn for_each_primitive(self, visit: impl FnMut(DrawPrimitive)) {
        if let Some(shapes) = self.recorded() {
            shapes.recorder.for_each_shape_in(&shapes.segments, visit);
        }
    }
}
