use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{BrushRecord, ShapeRecordBody};

// What the slices of a path share, as a row of an arena chunk's brush table:
// a slice of its own holds no more than its sides.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct PathRow {
    brush: u32,
    flags: u32,
    placement: u32,
    // The place of the path's record in the buffer, from which its depth
    // counts.
    pub(super) instance: u32,
    color: [f32; 4],
    // The table's rows are as long as a brush.
    reserved: [u32; 4],
}

impl PathRow {
    pub(super) fn of(body: &ShapeRecordBody, instance: u32) -> Self {
        Self {
            brush: body.brush,
            flags: body.flags,
            placement: body.placement,
            instance,
            color: body.color,
            reserved: [0; 4],
        }
    }
}

impl From<PathRow> for BrushRecord {
    fn from(row: PathRow) -> Self {
        bytemuck::cast(row)
    }
}
