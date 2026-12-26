use cranpose_ui_graphics::{GradientStopRecord, RecordTables};

use super::{
    BODY_BUFFER, BRUSH_BUFFER, CURVE_BUFFER, SIDE_TABLE, STORED_TABLES, TablesChange,
    UPLOAD_CHUNK_BYTES,
};

/// A run's tables as the update writes them: the recorded ones it compares
/// against `previous`, and the stops painted with the run's paint.
pub(super) struct TableUpdate<'a> {
    pub(super) previous: &'a RecordTables,
    pub(super) tables: &'a RecordTables,
    pub(super) painted_stops: &'a [GradientStopRecord],
    pub(super) stops_changed: bool,
}

impl TableUpdate<'_> {
    pub(super) fn bytes(&self, table: usize) -> &[u8] {
        match table {
            BODY_BUFFER => bytemuck::cast_slice(self.tables.shapes.bodies()),
            CURVE_BUFFER => bytemuck::cast_slice(self.tables.shapes.curves()),
            BRUSH_BUFFER => bytemuck::cast_slice(self.tables.brushes()),
            SIDE_TABLE => bytemuck::cast_slice(self.tables.shapes.sides()),
            _ => bytemuck::cast_slice(self.painted_stops),
        }
    }

    // How much of the tables an update that wrote `written` bytes changed.
    pub(super) fn change(&self, written: u64) -> TablesChange {
        self.change_of(usize::try_from(written).unwrap_or(usize::MAX))
    }

    // How much of the tables the update changes against the previous ones.
    pub(super) fn measured_change(&self) -> TablesChange {
        let mut changed = 0;
        for table in 0..STORED_TABLES {
            self.changes(table, |range| changed += range.len());
        }
        self.change_of(changed)
    }

    fn change_of(&self, written: usize) -> TablesChange {
        let tables = (0..STORED_TABLES).map(|table| self.bytes(table).len());
        if tables.sum::<usize>() <= written.saturating_mul(2) {
            TablesChange::Most
        } else {
            TablesChange::Little
        }
    }

    /// Calls `changed` with each byte range of `table` that differs from
    /// the previous tables.
    pub(super) fn changes(&self, table: usize, changed: impl FnMut(std::ops::Range<usize>)) {
        let previous: &[u8] = match table {
            BODY_BUFFER => bytemuck::cast_slice(self.previous.shapes.bodies()),
            CURVE_BUFFER => bytemuck::cast_slice(self.previous.shapes.curves()),
            BRUSH_BUFFER => bytemuck::cast_slice(self.previous.brushes()),
            SIDE_TABLE => bytemuck::cast_slice(self.previous.shapes.sides()),
            _ if self.stops_changed => &[],
            _ => self.bytes(table),
        };
        changed_ranges(previous, self.bytes(table), changed);
    }
}

/// Calls `changed` with the chunks of [`UPLOAD_CHUNK_BYTES`] of `data` that
/// differ from `previous`, joined when adjacent, and with everything past
/// the shorter of the two.
fn changed_ranges(previous: &[u8], data: &[u8], mut changed: impl FnMut(std::ops::Range<usize>)) {
    let shared = previous.len().min(data.len());
    let mut pending = None;
    let mut offset = 0;
    while offset < shared {
        let end = (offset + UPLOAD_CHUNK_BYTES).min(shared);
        let differs = data[offset..end] != previous[offset..end];
        match (differs, pending) {
            (true, None) => pending = Some(offset),
            (false, Some(from)) => {
                changed(from..offset);
                pending = None;
            }
            _ => {}
        }
        offset = end;
    }
    let from = pending.unwrap_or(shared);
    if from < data.len() {
        changed(from..data.len());
    }
}
