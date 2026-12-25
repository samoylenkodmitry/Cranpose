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

// The target a draw lands in: where its device space starts, its size,
// and the pass order its records' depth counts from in a pass with the
// depth pre-pass's buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MeshTarget {
    pub(crate) offset: [f32; 2],
    pub(crate) size: [f32; 2],
    pub(crate) depth_base: Option<f32>,
}

// The tables a draw's records index into.
#[derive(Clone, Copy)]
pub(crate) struct MeshRecords<'a> {
    pub(crate) bodies: &'a [ShapeRecordBody],
    pub(crate) curves: &'a [ShapeRecordCurve],
    pub(crate) brushes: &'a [BrushRecord],
    pub(crate) stops: &'a [GradientStopRecord],
}

// `value` on the 1/16 device pixel grid when the placement snaps.
pub(super) fn canonical(value: f32, canonicalize: bool) -> f32 {
    if canonicalize {
        value.signum() * (value.abs() * 16.0 + 0.5).floor() / 16.0
    } else {
        value
    }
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
    let left = canonical(
        (body.rect[0] - half + placement.offset[0]) * scale,
        placement.canonicalize,
    );
    let top = canonical(
        (body.rect[1] - half + placement.offset[1]) * scale,
        placement.canonicalize,
    );
    let right = canonical(
        (body.rect[0] + body.rect[2] + half + placement.offset[0]) * scale,
        placement.canonicalize,
    );
    let bottom = canonical(
        (body.rect[1] + body.rect[3] + half + placement.offset[1]) * scale,
        placement.canonicalize,
    );
    [left, top, right - left, bottom - top]
}
