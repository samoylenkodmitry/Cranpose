// A record drawn as the frame of four quads around a hole: the part of its
// rect that changes no pixel of the picture. A later opaque fill hides a
// hole in a solid fill (see `occlusion_cut`). A stroke has a hole of its
// own inside its inner edge, where the fragment stage discards every pixel
// of the whole quad. The vertex stage builds the strip from the hole that
// the record keeps in `arc_geometry`. The strip's quads share their corners
// and overlap nowhere. Each pixel they cover takes the colour that the whole
// quad gave it, where the record's pipeline shades from the fragment
// position and flat values alone.

use cranpose_ui_graphics::{
    BAND_VERTEX_PIXELS, FRAGMENT_KIND_STROKE, ShapeRecordBody, ShapeRecordCurve,
    band_class_segments, record_fragment_kind, strip_vertices,
};

use super::{DrawnSegment, PlacementData, RunDrawCall};
use crate::{run_geometry::ShapeFill, scene::PLACEMENT_TURNED};

// The record flag of a framed record, above every flag
// `cranpose_ui_graphics` packs (`RECORD_FRAMED` in shape.wgsl).
const RECORD_FRAMED: u32 = 1 << 25;
// The band class of a framed record's draw: a strip of four quads. A quad of
// the same draw leaves its later vertices on its last corner, so it draws
// as before.
pub(super) const FRAME_CLASS: u8 = 2;
const STROKE_KIND_BIT: u8 = 1 << FRAGMENT_KIND_STROKE;
// The least pixels of a stroke's hole that repay its frame. On a Mali-G31 the
// frame costs 1,500 cycles more than the quad: its vertices, and the pixels
// at the corners that two quads of the strip both shade. A pixel of the hole
// costs 1 cycle under a rounded clip, whose program discards it first, and
// 5.5 in the other programs, which run the distance field there.
const LEAST_HOLE: f32 = 512.0;
const LEAST_HOLE_UNDER_ROUNDED_CLIP: f32 = 2048.0;

// Whether a draw at band class `class` may join the draw at `into` before
// it: at the same class, or as quads joining a strip of the frame class.
// Each quad leaves its later vertices on its last corner. Without this join
// every framed record would split the draws of the records after it.
pub(super) fn joins(into: u8, class: u8) -> bool {
    into == class || (into == FRAME_CLASS && class == 0)
}

// The vertices `records`, drawn at band class `from`, add when they instance
// over the strip of class `to` instead.
pub(super) fn joined_vertices(into: u8, from: u8, records: &std::ops::Range<u32>) -> u64 {
    if into == from {
        0
    } else {
        widened_vertices(from, into, records)
    }
}

fn widened_vertices(from: u8, to: u8, records: &std::ops::Range<u32>) -> u64 {
    let added = strip_vertices(band_class_segments(to)) - strip_vertices(band_class_segments(from));
    u64::from(added) * u64::from(records.end - records.start)
}

// A rect in the device pixels where the vertex stage places a chunk's
// records: left, top, right, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct DeviceRect(pub(super) [f32; 4]);

impl DeviceRect {
    // Where `placement`, which must not turn, draws a rect of its records.
    pub(super) fn placed([x, y, width, height]: [f32; 4], placement: &PlacementData) -> Self {
        let [dx, dy] = placement.offset;
        let scale = placement.root_scale;
        Self([
            (x + dx) * scale,
            (y + dy) * scale,
            (x + width + dx) * scale,
            (y + height + dy) * scale,
        ])
    }

    pub(super) fn area(self) -> f32 {
        let [left, top, right, bottom] = self.0;
        (right - left).max(0.0) * (bottom - top).max(0.0)
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        left < other_right && right > other_left && top < other_bottom && bottom > other_top
    }

    pub(super) fn contains(self, other: Self) -> bool {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        left <= other_left && top <= other_top && right >= other_right && bottom >= other_bottom
    }

    pub(super) fn intersection(self, other: Self) -> Self {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        Self([
            left.max(other_left),
            top.max(other_top),
            right.min(other_right),
            bottom.min(other_bottom),
        ])
    }

    // The part of this rounded rect, whose largest corner radius is
    // `radius`, that lies a pixel or more inside its outline, cut to `clip`,
    // with its edges on whole pixels. Of the two bands that its corners
    // leave whole it is the larger, so a wide card keeps its long edges out.
    // `None` when nothing is left. The pixel covers the anti-aliased edge
    // and the sixteenth by which the vertex stage may move an edge.
    pub(super) fn core(self, radius: f32, clip: Option<Self>) -> Option<Self> {
        let [left, top, right, bottom] = self.0;
        let band = |across: f32, down: f32| {
            let band = Self([left + across, top + down, right - across, bottom - down]);
            let [left, top, right, bottom] = clip.map_or(band, |clip| band.intersection(clip)).0;
            Self([left.ceil(), top.ceil(), right.floor(), bottom.floor()])
        };
        let (wide, tall) = (band(1.0, radius + 1.0), band(radius + 1.0, 1.0));
        let core = if wide.area() >= tall.area() {
            wide
        } else {
            tall
        };
        (core.area() > 0.0).then_some(core)
    }
}

// Draws `body`, a record of `draw`, as the frame around `hole`, of which
// `hidden` pixels are new to the record's hole.
pub(super) fn frame(
    (body, hole, hidden): (&mut ShapeRecordBody, DeviceRect, f32),
    draw: &mut RunDrawCall,
    fill: Option<&mut ShapeFill>,
) {
    if let Some(fill) = fill {
        fill.hide(body, f64::from(hidden));
        if draw.band_class < FRAME_CLASS {
            fill.vertices += widened_vertices(draw.band_class, FRAME_CLASS, &draw.records);
        }
    }
    body.flags |= RECORD_FRAMED;
    body.arc_geometry = hole.0;
    draw.band_class = draw.band_class.max(FRAME_CLASS);
}

// Draws `body` whole again.
pub(super) fn unframe(body: &mut ShapeRecordBody) {
    body.flags &= !RECORD_FRAMED;
}

// Whether `segment` may hold a stroke that draws as a frame: a turned one
// shades from an interpolated position, which another triangle rounds
// otherwise.
#[inline]
pub(super) fn frames_strokes(segment: &DrawnSegment, placement: &PlacementData) -> bool {
    segment.kinds & STROKE_KIND_BIT != 0
        && placement.flags & PLACEMENT_TURNED == 0
        && segment.key.variant.shades_flat()
}

// Draws as frames the strokes among `segment`'s records, just laid under
// `placement` in `draw`, whose hole repays the frame.
#[inline(never)]
pub(super) fn frame_strokes(
    (bodies, curves, placement): (&mut [ShapeRecordBody], &[ShapeRecordCurve], &PlacementData),
    segment: &DrawnSegment,
    draw: &mut RunDrawCall,
    mut fill: Option<&mut ShapeFill>,
) {
    let least_hole = if placement.clip_radius > 0.0 {
        LEAST_HOLE_UNDER_ROUNDED_CLIP
    } else {
        LEAST_HOLE
    };
    let records = segment.records.start as usize..segment.records.end as usize;
    for (body, curve) in bodies[records.clone()].iter_mut().zip(&curves[records]) {
        if record_fragment_kind(body.flags) != FRAGMENT_KIND_STROKE || body.is_banded() {
            continue;
        }
        let Some(hole) = stroke_hole(body, curve, placement) else {
            continue;
        };
        // The first frame of a draw widens the strip of every record there.
        let added = widened_vertices(draw.band_class.min(FRAME_CLASS), FRAME_CLASS, &draw.records);
        let hidden = hole.area();
        if hidden >= least_hole.max(added as f32 * BAND_VERTEX_PIXELS) {
            frame((body, hole, hidden), draw, fill.as_deref_mut());
        }
    }
}

// Where a stroke covers no pixel: the core of its inner edge.
fn stroke_hole(
    body: &ShapeRecordBody,
    curve: &ShapeRecordCurve,
    placement: &PlacementData,
) -> Option<DeviceRect> {
    let half = body.stroke_width.max(0.0) * 0.5;
    let [x, y, width, height] = body.rect;
    let inner = [x + half, y + half, width - 2.0 * half, height - 2.0 * half];
    let radius = max_corner_radius(curve.radii).min(width.min(height) * 0.5) - half;
    DeviceRect::placed(inner, placement).core(radius.max(0.0) * placement.root_scale, None)
}

pub(super) fn max_corner_radius(radii: [f32; 4]) -> f32 {
    radii.into_iter().fold(0.0, f32::max)
}
