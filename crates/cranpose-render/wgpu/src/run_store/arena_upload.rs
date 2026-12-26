use std::ops::Range;

use cranpose_ui_graphics::SliceSide;

use super::{BRUSH_BUFFER, BUFFER_COUNT, ELEMENT_SIZES};

// The tables of an arena chunk and the order in which its buffers take them.
#[derive(Clone, Copy)]
pub(super) struct ArenaUpload<'a> {
    pub(super) tables: [&'a [u8]; BUFFER_COUNT],
    // The ranges of the bodies and of the curves in the buffers' order.
    pub(super) records: &'a [Range<u32>],
    // The sides of the chunk's paths, which stand behind its brushes, and
    // their ranges in the buffer's order.
    pub(super) sides: &'a [SliceSide],
    pub(super) side_order: &'a [Range<u32>],
}

impl<'a> ArenaUpload<'a> {
    // The bytes that `table`'s buffer takes.
    pub(super) fn len(&self, table: usize) -> usize {
        self.tables[table].len() + size_of_val(self.sides_behind(table))
    }

    // The bytes that `table`'s buffer takes, part by part.
    pub(super) fn parts(&self, table: usize) -> impl Iterator<Item = &'a [u8]> + use<'a> {
        let Self {
            tables,
            records,
            side_order,
            ..
        } = *self;
        let (bytes, size) = (tables[table], ELEMENT_SIZES[table]);
        let sides = self.sides_behind(table);
        let (records, whole) = if table < BRUSH_BUFFER {
            (records, &bytes[..0])
        } else {
            (&records[..0], bytes)
        };
        let side_order = if sides.is_empty() {
            &side_order[..0]
        } else {
            side_order
        };
        records
            .iter()
            .map(move |range| &bytes[range.start as usize * size..range.end as usize * size])
            .chain(std::iter::once(whole))
            .chain(side_order.iter().map(move |range| {
                bytemuck::cast_slice(&sides[range.start as usize..range.end as usize])
            }))
    }

    fn sides_behind(&self, table: usize) -> &'a [SliceSide] {
        if table == BRUSH_BUFFER {
            self.sides
        } else {
            &[]
        }
    }
}
