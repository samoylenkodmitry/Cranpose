// What a later opaque fill hides of the fills laid before it in one arena
// chunk, cut where the chunk's records are laid. A fill whole under the
// interior of a later opaque fill draws nothing. A solid fill partly under
// one draws as the strip of four quads around the hidden part. The vertex
// stage builds the strip from the hole that the record keeps in
// `arc_geometry`. The records between the two draw into the same render
// pass, one after the other. None of them reads the target, so the opaque
// interior covers the hidden pixels whatever was drawn there before it. The
// search keeps to the draws since the chunk's last cut. A cut draws held
// glyphs, images, a stored run or a composite between the chunk's draws,
// then clears the kept fills. Every pipeline that a solid draw can take by
// a join shades an unturned record from the fragment position and flat
// values: the pipeline of vertex gradients gives a record without one its
// colour whole.

use cranpose_ui_graphics::{
    BlendMode, FRAGMENT_KIND_FILL, OCCLUDER_MIN_AREA, ShapeRecordBody, ShapeRecordCurve,
    band_class_segments, interior_occludes, record_fragment_kind, strip_vertices, whole,
};

use super::{DrawnSegment, PlacementData, RunDrawCall};
use crate::{
    ablation::Ablation,
    run_geometry::ShapeFill,
    scene::{PLACEMENT_CLIPPED, PLACEMENT_FILTERED, PLACEMENT_PAINTED, PLACEMENT_TURNED},
};

// The record flag of a framed fill, above every flag `cranpose_ui_graphics`
// packs (`RECORD_FRAMED` in shape.wgsl).
const RECORD_FRAMED: u32 = 1 << 25;
// The band class of a framed fill's draw: a strip of four quads. A quad of
// the same draw leaves its later vertices on its last corner, so it draws
// as before.
const FRAME_CLASS: u8 = 2;
// Whether a draw at band class `class` may join the draw at `into` before
// it: at the same class, or as quads joining a strip of the frame class.
// Each quad leaves its later vertices on its last corner. Without this join
// every framed fill would split the draws of the records after it.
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

// The count of latest fills kept for a later opaque interior to hide. An
// opaque fill hides what was painted shortly before it: a nested background
// hides its parent's background, a card hides the panel under it.
const KEPT_FILLS: usize = 8;
const KEPT_MASK: usize = KEPT_FILLS - 1;
const FILL_KIND_BIT: u8 = 1 << FRAGMENT_KIND_FILL;

// A rect in the device pixels where the vertex stage places a chunk's
// records: left, top, right, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DeviceRect([f32; 4]);

impl DeviceRect {
    fn area(self) -> f32 {
        let [left, top, right, bottom] = self.0;
        (right - left).max(0.0) * (bottom - top).max(0.0)
    }

    fn overlaps(self, other: Self) -> bool {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        left < other_right && right > other_left && top < other_bottom && bottom > other_top
    }

    fn contains(self, other: Self) -> bool {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        left <= other_left && top <= other_top && right >= other_right && bottom >= other_bottom
    }

    fn intersection(self, other: Self) -> Self {
        let [left, top, right, bottom] = self.0;
        let [other_left, other_top, other_right, other_bottom] = other.0;
        Self([
            left.max(other_left),
            top.max(other_top),
            right.min(other_right),
            bottom.min(other_bottom),
        ])
    }
}

// Cold metadata of a fill kept since the chunk's last cut; its device rect
// lives in `OcclusionCut::rects` so overlap tests touch only the rects.
#[derive(Clone, Copy, Debug, Default)]
struct KeptMeta {
    // Its index in the chunk's records. Its draw's index in the chunk's draws.
    record: u32,
    draw: u32,
    // The device area of its part that later interiors hide so far. The
    // least area worth a frame: the strip costs its draw six more vertices
    // a record.
    hidden: f32,
    least_hidden: f32,
    // Whether its pixels take their colour from the fragment position and
    // flat values alone, so a strip shades each one as the quad did.
    shades_flat: bool,
}

#[derive(Debug, Default)]
pub(super) struct OcclusionCut {
    rects: [DeviceRect; KEPT_FILLS],
    meta: [KeptMeta; KEPT_FILLS],
    // Ring cursor of the oldest kept fill. Invariant: `len < KEPT_FILLS`
    // implies `head == 0`, so live entries always occupy slots `0..len`.
    head: usize,
    len: usize,
    // `CRANPOSE_ABLATE=occlusion_cut`, read as each chunk opens: every fill
    // draws whole.
    left_out: bool,
}

impl OcclusionCut {
    pub(super) fn open(&mut self) {
        self.head = 0;
        self.len = 0;
        self.left_out = Ablation::current().occlusion_cut;
    }

    pub(super) fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    // Fast filter run inline at `push_draw`: rejects segments with no fills,
    // turned placements, and segments with no eligible fill of at least
    // `OCCLUDER_MIN_AREA`, returning the index of the first eligible fill so
    // `lay` starts there and reads each body at most once. Only the first
    // body is tested inline so the scan loop never bloats `PassPrep::append`.
    #[inline]
    pub(super) fn first_eligible(
        &self,
        bodies: &[ShapeRecordBody],
        placement: &PlacementData,
        segment: &DrawnSegment,
    ) -> Option<usize> {
        if self.left_out
            || segment.kinds & FILL_KIND_BIT == 0
            || placement.flags & PLACEMENT_TURNED != 0
        {
            return None;
        }
        let start = segment.records.start as usize;
        let end = segment.records.end as usize;
        if is_eligible_fill(&bodies[start], segment.kinds) {
            return Some(start);
        }
        if start + 1 == end {
            return None;
        }
        scan_first_eligible(bodies, start + 1, end, segment.kinds)
    }

    // Cuts what each of `segment`'s records from `first_index` on, just laid
    // under `placement`, hides of the fills laid before it, then keeps it for
    // the records after it. `draw_index` is the chunk's draw that holds them.
    #[inline(never)]
    pub(super) fn lay(
        &mut self,
        (bodies, curves, placement): (&mut [ShapeRecordBody], &[ShapeRecordCurve], &PlacementData),
        (draws, draw_index): (&mut [RunDrawCall], usize),
        (segment, first_index): (&DrawnSegment, usize),
        mut fill: Option<&mut ShapeFill>,
    ) {
        let can_hide = segment.key.blend_mode == BlendMode::SrcOver
            && segment.occluders
            && placement_can_occlude(placement);
        let shades_flat = segment.key.variant.shades_flat();
        let [dx, dy] = placement.offset;
        let scale = placement.root_scale;
        let least_hidden = OCCLUDER_MIN_AREA * scale * scale;
        let clip = (placement.flags & PLACEMENT_CLIPPED != 0).then(|| {
            let [x, y, width, height] = placement.clip;
            DeviceRect([x, y, x + width, y + height])
        });
        for index in first_index..segment.records.end as usize {
            let body = &bodies[index];
            if index != first_index && !is_eligible_fill(body, segment.kinds) {
                continue;
            }
            let [x, y, width, height] = body.rect;
            let rect = DeviceRect([
                (x + dx) * scale,
                (y + dy) * scale,
                (x + width + dx) * scale,
                (y + height + dy) * scale,
            ]);
            let brush = body.brush;
            if can_hide
                && self.len > 0
                && brush == 0
                && body.color[3] >= 1.0
                && self.overlaps_any(rect)
            {
                let curve = &curves[index];
                let max_radius = max_corner_radius(curve.radii);
                if let Some(interior) = opaque_interior(rect, max_radius, scale, clip)
                    && fill_occludes(body, curve, max_radius)
                {
                    self.hide(interior, (bodies, draws), fill.as_deref_mut());
                }
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "chunk record and draw indices fit in u32"
            )]
            let meta = KeptMeta {
                record: index as u32,
                draw: draw_index as u32,
                hidden: 0.0,
                least_hidden,
                shades_flat: shades_flat && brush == 0,
            };
            self.keep(rect, meta);
        }
    }

    fn overlaps_any(&self, rect: DeviceRect) -> bool {
        self.rects[..self.len]
            .iter()
            .any(|&kept| rect.overlaps(kept))
    }

    // Keeps a fill in record order in a ring buffer, overwriting the earliest
    // kept fill once full.
    fn keep(&mut self, rect: DeviceRect, meta: KeptMeta) {
        let slot = if self.len < KEPT_FILLS {
            let slot = self.len;
            self.len += 1;
            slot
        } else {
            let slot = self.head;
            self.head = (self.head + 1) & KEPT_MASK;
            slot
        };
        self.rects[slot] = rect;
        self.meta[slot] = meta;
    }

    // Drops the kept fills that `interior` covers whole. Frames each kept
    // fill whose hidden part `interior` makes larger than before.
    fn hide(
        &mut self,
        interior: DeviceRect,
        (bodies, draws): (&mut [ShapeRecordBody], &mut [RunDrawCall]),
        mut fill: Option<&mut ShapeFill>,
    ) {
        let mut removed_mask = 0u8;
        for slot in 0..self.len {
            let kept_rect = self.rects[slot];
            if !interior.overlaps(kept_rect) {
                continue;
            }
            let kept = &mut self.meta[slot];
            let body = &mut bodies[kept.record as usize];
            if interior.contains(kept_rect) {
                if let Some(fill) = fill.as_deref_mut() {
                    fill.hide(body, f64::from(kept_rect.area() - kept.hidden));
                }
                body.rect[2] = 0.0;
                body.rect[3] = 0.0;
                body.flags &= !RECORD_FRAMED;
                removed_mask |= 1 << slot;
                continue;
            }
            let hole = interior.intersection(kept_rect);
            let hidden = hole.area();
            if kept.shades_flat && hidden >= kept.least_hidden && hidden > kept.hidden {
                if let Some(fill) = fill.as_deref_mut() {
                    fill.hide(body, f64::from(hidden - kept.hidden));
                }
                body.flags |= RECORD_FRAMED;
                body.arc_geometry = hole.0;
                let draw = &mut draws[kept.draw as usize];
                if draw.band_class < FRAME_CLASS {
                    if let Some(fill) = fill.as_deref_mut() {
                        fill.vertices +=
                            widened_vertices(draw.band_class, FRAME_CLASS, &draw.records);
                    }
                    draw.band_class = FRAME_CLASS;
                }
                kept.hidden = hidden;
            }
        }
        if removed_mask != 0 {
            self.compact(removed_mask);
        }
    }

    #[cold]
    fn compact(&mut self, removed_mask: u8) {
        let mut next_rects = [DeviceRect::default(); KEPT_FILLS];
        let mut next_meta = [KeptMeta::default(); KEPT_FILLS];
        let mut write = 0;
        for offset in 0..self.len {
            let slot = (self.head + offset) & KEPT_MASK;
            if removed_mask & (1 << slot) != 0 {
                continue;
            }
            next_rects[write] = self.rects[slot];
            next_meta[write] = self.meta[slot];
            write += 1;
        }
        self.rects[..write].copy_from_slice(&next_rects[..write]);
        self.meta[..write].copy_from_slice(&next_meta[..write]);
        self.head = 0;
        self.len = write;
    }
}

#[inline]
fn is_eligible_fill(body: &ShapeRecordBody, kinds: u8) -> bool {
    let [_, _, width, height] = body.rect;
    width > 0.0
        && height > 0.0
        && width * height >= OCCLUDER_MIN_AREA
        && (kinds == FILL_KIND_BIT || record_fragment_kind(body.flags) == FRAGMENT_KIND_FILL)
}

#[inline(never)]
fn scan_first_eligible(
    bodies: &[ShapeRecordBody],
    start: usize,
    end: usize,
    kinds: u8,
) -> Option<usize> {
    if kinds == FILL_KIND_BIT {
        for (offset, body) in bodies[start..end].iter().enumerate() {
            let [_, _, width, height] = body.rect;
            if width > 0.0 && height > 0.0 && width * height >= OCCLUDER_MIN_AREA {
                return Some(start + offset);
            }
        }
    } else {
        for (offset, body) in bodies[start..end].iter().enumerate() {
            let [_, _, width, height] = body.rect;
            if width > 0.0
                && height > 0.0
                && width * height >= OCCLUDER_MIN_AREA
                && record_fragment_kind(body.flags) == FRAGMENT_KIND_FILL
            {
                return Some(start + offset);
            }
        }
    }
    None
}

fn placement_can_occlude(placement: &PlacementData) -> bool {
    let paint_passes = placement.flags & PLACEMENT_PAINTED == 0 || placement.alpha >= 1.0;
    paint_passes && placement.flags & PLACEMENT_FILTERED == 0 && placement.clip_radius <= 0.0
}

fn max_corner_radius(radii: [f32; 4]) -> f32 {
    0.0_f32
        .max(radii[0])
        .max(radii[1])
        .max(radii[2])
        .max(radii[3])
}

#[inline]
fn fill_occludes(body: &ShapeRecordBody, curve: &ShapeRecordCurve, max_radius: f32) -> bool {
    if max_radius == 0.0 {
        return true;
    }
    let [_, _, width, height] = body.rect;
    let inset_span = 2.0 * max_radius;
    let safe_band = width > inset_span
        && height > inset_span
        && ((width - inset_span) * height).max(width * (height - inset_span)) >= OCCLUDER_MIN_AREA;
    safe_band || interior_occludes(body, curve)
}

// The part of an opaque fill at `rect` where the fill covers every pixel
// centre with its whole colour: the rect inset by its largest corner radius
// and a pixel, cut to its clip, with its edges on whole pixels. `None` when
// nothing is left.
fn opaque_interior(
    rect: DeviceRect,
    max_radius: f32,
    scale: f32,
    clip: Option<DeviceRect>,
) -> Option<DeviceRect> {
    let inset = if max_radius == 0.0 {
        1.0
    } else {
        max_radius * scale + 1.0
    };
    let [left, top, right, bottom] = rect.0;
    let mut interior = DeviceRect([left + inset, top + inset, right - inset, bottom - inset]);
    if let Some(clip) = clip {
        interior = interior.intersection(clip);
    }
    let [left, top, right, bottom] = interior.0;
    let snapped = DeviceRect([
        whole::ceil(left),
        whole::ceil(top),
        whole::floor(right),
        whole::floor(bottom),
    ]);
    let [left, top, right, bottom] = snapped.0;
    (right > left && bottom > top).then_some(snapped)
}
