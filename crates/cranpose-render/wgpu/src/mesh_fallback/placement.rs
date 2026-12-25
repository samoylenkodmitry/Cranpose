// Where a placement puts its records, and the tables they index into.

use cranpose_ui_graphics::{
    BrushRecord, FRAGMENT_KIND_STROKE, GradientStopRecord, ShapeRecordBody, ShapeRecordCurve,
};

pub(super) type Point = [f32; 2];

// A record's layer alpha and colour filter, applied as the shape stage's
// `paint` applies them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshPaint {
    pub(crate) alpha: f32,
    pub(crate) filter: Option<([[f32; 4]; 4], [f32; 4])>,
}

// Where a placement puts its records' device pixels, and how it paints
// them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshPlacement {
    pub(crate) offset: [f32; 2],
    pub(crate) scale: f32,
    pub(crate) canonicalize: bool,
    // The device clip as x, y, width and height.
    pub(crate) clip: Option<[f32; 4]>,
    // The turn (row-major 2x2) and translation into the target's space.
    pub(crate) turn: Option<([f32; 4], [f32; 2])>,
    pub(crate) paint: Option<MeshPaint>,
}

impl MeshPlacement {
    // The clip that cuts the triangles: a turned placement has none.
    pub(super) fn cutting_clip(&self) -> Option<[f32; 4]> {
        self.clip.filter(|_| self.turn.is_none())
    }

    // `value` on the 1/16 device pixel grid when the placement snaps.
    pub(super) fn snapped(&self, value: f32) -> f32 {
        if self.canonicalize {
            value.signum() * (value.abs() * 16.0 + 0.5).floor() / 16.0
        } else {
            value
        }
    }
}

// The target a draw lands in: where its device space starts, its size,
// and the pass order its records' depth counts from in a pass with the
// depth pre-pass's buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshTarget {
    pub(crate) offset: [f32; 2],
    pub(crate) size: [f32; 2],
    pub(crate) depth_base: Option<f32>,
}

impl MeshTarget {
    // The depth of the record at `index` of the tables.
    pub(super) fn depth(&self, index: usize) -> f32 {
        self.depth_base.map_or(0.0, |base| {
            (1.0 - (base + index as f32 + 1.0) * DEPTH_STEP).max(0.0)
        })
    }
}

// The shape stage's step between two records' depths.
const DEPTH_STEP: f32 = 1.0 / 65_535.0;

// The tables a draw's records index into.
#[derive(Clone, Copy)]
pub(crate) struct MeshRecords<'a> {
    pub(crate) bodies: &'a [ShapeRecordBody],
    pub(crate) curves: &'a [ShapeRecordCurve],
    pub(crate) brushes: &'a [BrushRecord],
    pub(crate) stops: &'a [GradientStopRecord],
}

// The device rect a fill or stroke rasterizes, as x, y, width and height:
// a stroke's outer half included.
pub(super) fn record_edges(body: &ShapeRecordBody, placement: &MeshPlacement) -> [f32; 4] {
    let kind = cranpose_ui_graphics::record_fragment_kind(body.flags);
    let half = if kind == FRAGMENT_KIND_STROKE {
        body.stroke_width * 0.5
    } else {
        0.0
    };
    let scale = placement.scale;
    let left = placement.snapped((body.rect[0] - half + placement.offset[0]) * scale);
    let top = placement.snapped((body.rect[1] - half + placement.offset[1]) * scale);
    let right =
        placement.snapped((body.rect[0] + body.rect[2] + half + placement.offset[0]) * scale);
    let bottom =
        placement.snapped((body.rect[1] + body.rect[3] + half + placement.offset[1]) * scale);
    [left, top, right - left, bottom - top]
}
