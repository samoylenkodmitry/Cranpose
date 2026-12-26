// What a reader sees of a shape item.

use std::{ops::Range, sync::Arc};

use cranpose_ui_graphics::{DrawPrimitive, Rect, ShapeRecorder};

use super::{
    shape_chunks::{ShapeChunks, ShapeRun},
    solid_fills::SolidFill,
};

#[derive(Clone, Copy)]
pub(super) enum ShapeRefKind<'a> {
    Chunk {
        run: &'a ShapeRun,
        chunks: &'a ShapeChunks,
    },
    Solid(&'a SolidFill),
}

/// A shape item as a reader sees it: either shapes recorded into a shared chunk
/// or a compact solid background fill.
#[derive(Clone, Copy)]
pub struct ShapeRef<'a>(pub(super) ShapeRefKind<'a>);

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

enum ShapePrimitives<I> {
    Solid(std::option::IntoIter<DrawPrimitive>),
    Chunk(I),
}

impl<I: Iterator<Item = DrawPrimitive>> Iterator for ShapePrimitives<I> {
    type Item = DrawPrimitive;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Solid(iter) => iter.next(),
            Self::Chunk(iter) => iter.next(),
        }
    }
}

impl<'a> ShapeRef<'a> {
    /// The chunk-recorded shapes the item draws, or `None` for an empty item or
    /// a compact [`SolidFill`] (read via [`Self::as_solid_fill`]).
    #[inline]
    pub fn recorded(self) -> Option<RecordedShapes<'a>> {
        match self.0 {
            ShapeRefKind::Chunk { run, chunks } => chunks.recorded(run),
            ShapeRefKind::Solid(_) => None,
        }
    }

    /// The compact solid background fill, when the item is stored directly as one.
    #[inline]
    pub fn as_solid_fill(self) -> Option<SolidFill> {
        match self.0 {
            ShapeRefKind::Solid(fill) => Some(*fill),
            ShapeRefKind::Chunk { .. } => None,
        }
    }

    /// The rect the item's pixels lie within, in its record's space; `None`
    /// for an item that draws nothing.
    #[inline]
    pub fn coverage(self) -> Option<Rect> {
        match self.0 {
            ShapeRefKind::Chunk { run, chunks } => chunks.draws(run).then_some(run.coverage),
            ShapeRefKind::Solid(fill) => Some(fill.rect()),
        }
    }

    /// A hash of what the item draws, which the other items of its chunk
    /// leave alone.
    #[inline]
    pub fn print(self) -> u64 {
        match self.0 {
            ShapeRefKind::Chunk { run, .. } => run.print,
            ShapeRefKind::Solid(fill) => fill.print(),
        }
    }

    /// The primitives the item draws, in order.
    pub fn primitives(self) -> impl Iterator<Item = DrawPrimitive> + 'a {
        match self.0 {
            ShapeRefKind::Solid(fill) => ShapePrimitives::Solid(Some(fill.primitive()).into_iter()),
            ShapeRefKind::Chunk { run, chunks } => ShapePrimitives::Chunk(
                chunks
                    .recorded(run)
                    .into_iter()
                    .flat_map(|shapes| shapes.recorder.shape_primitives_in(&shapes.segments)),
            ),
        }
    }

    /// Runs `visit` on what [`Self::primitives`] yields, without the
    /// iterator's step between segments.
    pub fn for_each_primitive(self, mut visit: impl FnMut(DrawPrimitive)) {
        match self.0 {
            ShapeRefKind::Solid(fill) => visit(fill.primitive()),
            ShapeRefKind::Chunk { run, chunks } => {
                if let Some(shapes) = chunks.recorded(run) {
                    shapes.recorder.for_each_shape_in(&shapes.segments, visit);
                }
            }
        }
    }
}
