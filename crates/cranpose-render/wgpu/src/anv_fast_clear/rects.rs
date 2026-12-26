use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, BlendMode, BrushRecord,
    GradientStopRecord, Point, RECORD_KIND_RECT, RecordLane, RecordTables, ShapeRecord, TileMode,
};

use crate::{
    draw_pass::{
        FirstRun, PassSegment, PassSegments, ResolvedComposite, ResolvedCompositeKind,
        SegmentLayout, op_draw_bounds,
    },
    geometry::{device_rect, snap_delta_for_anchor},
    run_geometry::device_shape_edges,
    scene::{DrawOpKind, RunDraw},
};

const MAX_COVERS: usize = 16;
pub(super) const MAX_PRE_CLEAR_RECTS: usize = 8;
const MAX_SUBTRACT_PIECES: usize = 8;
const MAX_COALESCE_WASTE_PX: u64 = 4096;

#[derive(Clone, Copy, PartialEq)]
struct Rect4 {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect4 {
    const ZERO: Self = Self {
        x0: 0.0,
        y0: 0.0,
        x1: 0.0,
        y1: 0.0,
    };

    #[inline]
    fn intersects(self, other: Self) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        (x1 > x0 && y1 > y0).then_some(Self { x0, y0, x1, y1 })
    }

    fn area(self) -> f32 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn contains(self, other: Self) -> bool {
        other.x0 >= self.x0 && other.y0 >= self.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }
}

#[derive(Clone, Copy)]
pub(super) struct PixelRect([u32; 4]);

impl PixelRect {
    const ZERO: Self = Self([0; 4]);

    fn area(self) -> u64 {
        u64::from(self.0[2] - self.0[0]) * u64::from(self.0[3] - self.0[1])
    }

    fn contains(self, other: Self) -> bool {
        other.0[0] >= self.0[0]
            && other.0[1] >= self.0[1]
            && other.0[2] <= self.0[2]
            && other.0[3] <= self.0[3]
    }

    fn contains_rect4(self, raw: Rect4) -> bool {
        raw.x0 >= self.0[0] as f32
            && raw.y0 >= self.0[1] as f32
            && raw.x1 <= self.0[2] as f32
            && raw.y1 <= self.0[3] as f32
    }

    fn union(self, other: Self) -> Self {
        Self([
            self.0[0].min(other.0[0]),
            self.0[1].min(other.0[1]),
            self.0[2].max(other.0[2]),
            self.0[3].max(other.0[3]),
        ])
    }

    fn near_or_overlapping(self, other: Self) -> bool {
        self.0[0] <= other.0[2].saturating_add(8)
            && other.0[0] <= self.0[2].saturating_add(8)
            && self.0[1] <= other.0[3].saturating_add(8)
            && other.0[1] <= self.0[3].saturating_add(8)
    }

    fn merge_waste(self, other: Self) -> u64 {
        self.union(other)
            .area()
            .saturating_sub(self.area())
            .saturating_sub(other.area())
    }

    pub(super) fn scissor(self) -> (u32, u32, u32, u32) {
        (
            self.0[0],
            self.0[1],
            self.0[2] - self.0[0],
            self.0[3] - self.0[1],
        )
    }
}

struct BoundedList<T: Copy, const N: usize> {
    items: [T; N],
    len: usize,
}

impl<T: Copy, const N: usize> BoundedList<T, N> {
    const fn new(fill: T) -> Self {
        Self {
            items: [fill; N],
            len: 0,
        }
    }

    #[inline]
    fn as_slice(&self) -> &[T] {
        &self.items[..self.len]
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.items[..self.len]
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn clear(&mut self) {
        self.len = 0;
    }

    #[inline]
    fn push(&mut self, value: T) {
        if self.len < N {
            self.items[self.len] = value;
            self.len += 1;
        }
    }

    #[inline]
    fn swap_remove(&mut self, index: usize) -> T {
        let removed = self.items[index];
        self.len -= 1;
        self.items[index] = self.items[self.len];
        removed
    }
}

pub(super) struct PreClearRects(BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>);

impl PreClearRects {
    #[inline]
    pub(super) fn as_slice(&self) -> &[PixelRect] {
        self.0.as_slice()
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

struct RectCollector {
    target_size: (u32, u32),
    covers: BoundedList<Rect4, MAX_COVERS>,
    rects: BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
}

impl RectCollector {
    fn new(target_size: (u32, u32)) -> Self {
        Self {
            target_size,
            covers: BoundedList::new(Rect4::ZERO),
            rects: BoundedList::new(PixelRect::ZERO),
        }
    }

    fn covers_all(&self, clip: Rect4) -> bool {
        self.covers
            .as_slice()
            .iter()
            .any(|cover| cover.contains(clip))
    }

    fn rects_cover_all(&self, clip: Rect4) -> bool {
        self.rects
            .as_slice()
            .iter()
            .any(|rect| rect.contains_rect4(clip))
    }

    fn push_cover(&mut self, incoming: Rect4) {
        push_cover(&mut self.covers, incoming);
    }

    fn record_blended(&mut self, raw: Rect4) {
        record_blended(
            raw,
            self.covers.as_slice(),
            &mut self.rects,
            self.target_size,
        );
    }
}

pub(super) fn collect_pre_clear_rects(
    segments: PassSegments<'_>,
    target_size: (u32, u32),
    layout: SegmentLayout,
) -> PreClearRects {
    let target_rect = Rect4 {
        x0: 0.0,
        y0: 0.0,
        x1: target_size.0 as f32,
        y1: target_size.1 as f32,
    };
    let mut collector = RectCollector::new(target_size);
    for segment in segments.iter() {
        if matches!(layout, SegmentLayout::SideBySide { .. }) {
            collector.covers.clear();
        }
        let Some(seg_clip) = segment_clip(&segment, target_rect) else {
            continue;
        };
        if !segment.transform.is_identity() {
            collector.record_blended(seg_clip);
        } else {
            collect_segment(&segment, seg_clip, &mut collector);
        }
        if collector.rects_cover_all(target_rect)
            || (!matches!(layout, SegmentLayout::SideBySide { .. })
                && collector.covers_all(target_rect))
        {
            break;
        }
    }
    PreClearRects(collector.rects)
}

fn segment_clip(segment: &PassSegment<'_>, target_rect: Rect4) -> Option<Rect4> {
    match segment.scissor {
        Some((x, y, w, h)) => Rect4 {
            x0: x as f32,
            y0: y as f32,
            x1: (x + w) as f32,
            y1: (y + h) as f32,
        }
        .intersect(target_rect),
        None => Some(target_rect),
    }
}

fn collect_segment(segment: &PassSegment<'_>, seg_clip: Rect4, collector: &mut RectCollector) {
    let mut oi = 0usize;
    let mut ci = 0usize;
    while oi < segment.ops.len() || ci < segment.composites.len() {
        if collector.covers_all(seg_clip) || collector.rects_cover_all(seg_clip) {
            break;
        }
        let take_op = match (segment.ops.get(oi), segment.composites.get(ci)) {
            // `draw_pass/op_items.rs` draws composites before ops on equal `z_index`.
            (Some(op), Some(comp)) => op.z_index() < comp.z_index,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if take_op {
            let op = &segment.ops[oi];
            let op_index = oi;
            oi += 1;
            match op.kind() {
                DrawOpKind::Run(index) | DrawOpKind::SolidFill(index) => {
                    let window = (op_index == 0)
                        .then(|| segment.first_run_window.clone())
                        .flatten();
                    inspect_shape_op(segment, *op, index, window, seg_clip, collector);
                }
                _ => {
                    if let Some(logical) = op_draw_bounds(segment.scene, *op, segment.scale) {
                        let raw = logical_to_target(logical, segment.scale, segment.offset);
                        if let Some(clipped) = raw.intersect(seg_clip) {
                            collector.record_blended(clipped);
                        }
                    }
                }
            }
        } else {
            let comp = &segment.composites[ci];
            ci += 1;
            inspect_composite(comp, segment.offset, seg_clip, collector);
        }
    }
}

fn inspect_composite(
    comp: &ResolvedComposite,
    offset: [f32; 2],
    seg_clip: Rect4,
    collector: &mut RectCollector,
) {
    let dest = Rect4 {
        x0: comp.dest.0 - offset[0],
        y0: comp.dest.1 - offset[1],
        x1: comp.dest.0 + comp.dest.2 - offset[0],
        y1: comp.dest.1 + comp.dest.3 - offset[1],
    };
    let clipped = match comp.scissor {
        Some(sc) => dest.intersect(Rect4 {
            x0: sc.0 - offset[0],
            y0: sc.1 - offset[1],
            x1: sc.0 + sc.2 - offset[0],
            y1: sc.1 + sc.3 - offset[1],
        }),
        None => Some(dest),
    };
    let Some(bounds) = clipped.and_then(|rect| rect.intersect(seg_clip)) else {
        return;
    };
    let is_src_replace = matches!(
        comp.kind,
        ResolvedCompositeKind::Blit {
            blend_mode: BlendMode::Src,
            rounded_mask: None,
            ..
        }
    );
    if is_src_replace {
        let interior = Rect4 {
            x0: bounds.x0.ceil(),
            y0: bounds.y0.ceil(),
            x1: bounds.x1.floor(),
            y1: bounds.y1.floor(),
        };
        if interior.x1 > interior.x0 && interior.y1 > interior.y0 {
            collector.push_cover(interior);
        }
    } else {
        collector.record_blended(bounds);
    }
}

struct RunContext<'a> {
    tables: Option<&'a RecordTables>,
    scale: f32,
    offset: [f32; 2],
    canonicalize: bool,
    run_offset: Point,
    run_clip: Option<Rect4>,
    run_clip_inner: Option<Rect4>,
    seg_clip: Rect4,
}

impl<'a> RunContext<'a> {
    fn new(
        segment: &PassSegment<'_>,
        placement: &crate::scene::Placement,
        tables: Option<&'a RecordTables>,
        seg_clip: Rect4,
    ) -> Self {
        let scale = segment.scale;
        let offset = segment.offset;
        let canonicalize = placement.has_snap_anchor();
        let snap = placement
            .snap_anchor()
            .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
        let run_offset = Point {
            x: placement.offset.x + snap.x,
            y: placement.offset.y + snap.y,
        };
        let run_clip = placement.clip().map(|clip| {
            let r = device_rect(clip, scale, canonicalize);
            Rect4 {
                x0: r.x - offset[0],
                y0: r.y - offset[1],
                x1: r.x + r.width - offset[0],
                y1: r.y + r.height - offset[1],
            }
        });
        let run_clip_inner = run_clip.map(|c| Rect4 {
            x0: c.x0.ceil(),
            y0: c.y0.ceil(),
            x1: c.x1.floor(),
            y1: c.y1.floor(),
        });
        Self {
            tables,
            scale,
            offset,
            canonicalize,
            run_offset,
            run_clip,
            run_clip_inner,
            seg_clip,
        }
    }

    fn inspect_shape(&self, record: &ShapeRecord, collector: &mut RectCollector) {
        let half_width = if record.is_stroked() {
            record.stroke_width * 0.5
        } else {
            0.0
        };
        let [left, top, right, bottom] = device_shape_edges(
            record.rect,
            half_width,
            self.run_offset,
            self.scale,
            self.canonicalize,
        );
        let pad = if record.kind() == RECORD_KIND_RECT && !record.is_stroked() {
            0.0
        } else {
            1.0
        };
        let raw = Rect4 {
            x0: left - self.offset[0] - pad,
            y0: top - self.offset[1] - pad,
            x1: right - self.offset[0] + pad,
            y1: bottom - self.offset[1] + pad,
        };
        let clipped = match self.run_clip {
            Some(clip) => raw.intersect(clip),
            None => Some(raw),
        }
        .and_then(|r| r.intersect(self.seg_clip));
        let Some(clipped) = clipped else {
            return;
        };

        let blend = record.blend_mode();
        if is_opaque_rect(self.tables, record, blend) {
            self.record_opaque_rect(
                record,
                [left, top, right, bottom],
                clipped,
                blend,
                collector,
            );
        } else if blend != BlendMode::Src {
            collector.record_blended(clipped);
        }
    }

    fn record_opaque_rect(
        &self,
        record: &ShapeRecord,
        [left, top, right, bottom]: [f32; 4],
        clipped: Rect4,
        blend: BlendMode,
        collector: &mut RectCollector,
    ) {
        let max_r = record.radii.into_iter().fold(0.0f32, f32::max);
        let inset = if max_r == 0.0 {
            0.0
        } else {
            max_r * self.scale + 1.0
        };
        let mut interior = Rect4 {
            x0: (left - self.offset[0] + inset).ceil(),
            y0: (top - self.offset[1] + inset).ceil(),
            x1: (right - self.offset[0] - inset).floor(),
            y1: (bottom - self.offset[1] - inset).floor(),
        };
        if let Some(inner_clip) = self.run_clip_inner {
            interior = Rect4 {
                x0: interior.x0.max(inner_clip.x0),
                y0: interior.y0.max(inner_clip.y0),
                x1: interior.x1.min(inner_clip.x1),
                y1: interior.y1.min(inner_clip.y1),
            };
        }
        let valid_interior = interior.intersect(self.seg_clip);
        if blend == BlendMode::SrcOver {
            record_rect_fringes(clipped, valid_interior, collector);
        }
        if let Some(inner) = valid_interior {
            collector.push_cover(inner);
        }
    }
}

fn is_opaque_rect(tables: Option<&RecordTables>, record: &ShapeRecord, blend: BlendMode) -> bool {
    record.kind() == RECORD_KIND_RECT
        && !record.is_stroked()
        && matches!(blend, BlendMode::SrcOver | BlendMode::Src)
        && match tables {
            Some(tables) => record_brush_is_opaque(tables, record),
            None => record.color[3] >= 1.0,
        }
}

fn record_rect_fringes(
    clipped: Rect4,
    valid_interior: Option<Rect4>,
    collector: &mut RectCollector,
) {
    let Some(inner) = valid_interior else {
        collector.record_blended(clipped);
        return;
    };
    if inner == clipped {
        return;
    }
    let Some(cut) = clipped.intersect(inner) else {
        collector.record_blended(clipped);
        return;
    };
    if cut.y0 > clipped.y0 {
        collector.record_blended(Rect4 {
            x0: clipped.x0,
            y0: clipped.y0,
            x1: clipped.x1,
            y1: cut.y0,
        });
    }
    if clipped.y1 > cut.y1 {
        collector.record_blended(Rect4 {
            x0: clipped.x0,
            y0: cut.y1,
            x1: clipped.x1,
            y1: clipped.y1,
        });
    }
    if cut.x0 > clipped.x0 {
        collector.record_blended(Rect4 {
            x0: clipped.x0,
            y0: cut.y0,
            x1: cut.x0,
            y1: cut.y1,
        });
    }
    if clipped.x1 > cut.x1 {
        collector.record_blended(Rect4 {
            x0: cut.x1,
            y0: cut.y0,
            x1: clipped.x1,
            y1: cut.y1,
        });
    }
}

fn record_op_fallback(
    segment: &PassSegment<'_>,
    op: crate::scene::DrawOp,
    seg_clip: Rect4,
    recorded: &mut bool,
    collector: &mut RectCollector,
) {
    if *recorded {
        return;
    }
    *recorded = true;
    if let Some(logical) = op_draw_bounds(segment.scene, op, segment.scale) {
        let raw = logical_to_target(logical, segment.scale, segment.offset);
        if let Some(clipped) = raw.intersect(seg_clip) {
            collector.record_blended(clipped);
        }
    }
}

fn inspect_shape_op(
    segment: &PassSegment<'_>,
    op: crate::scene::DrawOp,
    index: crate::scenes::DrawIndex,
    first_window: Option<FirstRun>,
    seg_clip: Rect4,
    collector: &mut RectCollector,
) {
    let drawn_range = FirstRun::drawn_range(first_window);
    if drawn_range.is_empty() {
        return;
    }
    let mut recorded_fallback = false;
    let (placement, run) = match op.kind() {
        DrawOpKind::Run(_) => {
            let run = segment.scene.run(index);
            (&run.placement, Some(run))
        }
        _ => (&segment.scene.solid_fill(index).placement, None),
    };
    if placement.paints() || placement.clip_rounded() {
        record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
        return;
    }
    let ctx = RunContext::new(segment, placement, run.map(RunDraw::tables), seg_clip);
    let Some(run) = run else {
        if drawn_range.start < 1 {
            let record = segment.scene.solid_fill(index).shape_record();
            ctx.inspect_shape(&record, collector);
        }
        return;
    };
    let tables = ctx.tables.expect("RunDraw context carries RecordTables");
    let mut ordinal = 0u32;
    let mut group_depth = 0u32;
    for seg_idx in run.segments.clone() {
        let Some(rec_seg) = tables.segments.get(seg_idx as usize) else {
            record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
            continue;
        };
        match rec_seg.lane {
            RecordLane::GroupStart => {
                group_depth = group_depth.saturating_add(1);
                record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
            }
            RecordLane::GroupEnd => group_depth = group_depth.saturating_sub(1),
            RecordLane::Content => {}
            RecordLane::Others => {
                record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
            }
            RecordLane::Shapes => {
                let seg_start = ordinal;
                ordinal = ordinal.saturating_add(rec_seg.count);
                let active = seg_start.max(drawn_range.start)..ordinal.min(drawn_range.end);
                if active.is_empty() {
                    continue;
                }
                if group_depth > 0 {
                    record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
                    continue;
                }
                if !inspect_shape_range(&ctx, rec_seg.start, seg_start, active, collector) {
                    record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
                }
            }
        }
    }
}

fn inspect_shape_range(
    ctx: &RunContext<'_>,
    seg_shape_start: u32,
    seg_start: u32,
    active: std::ops::Range<u32>,
    collector: &mut RectCollector,
) -> bool {
    let tables = ctx.tables.expect("shape range belongs to a RunDraw");
    let mut all_present = true;
    for ord in active {
        let rec_idx = seg_shape_start + (ord - seg_start);
        match tables.shapes.get(rec_idx as usize) {
            Some(record) => ctx.inspect_shape(&record, collector),
            None => all_present = false,
        }
    }
    all_present
}

fn record_brush_is_opaque(tables: &RecordTables, record: &ShapeRecord) -> bool {
    let Some((brush, stops)) = shape_brush_stops(tables, record) else {
        return false;
    };
    match brush {
        None => record.color[3] >= 1.0,
        Some(brush) => {
            matches!(
                brush.kind,
                BRUSH_KIND_LINEAR | BRUSH_KIND_RADIAL | BRUSH_KIND_SWEEP
            ) && brush.tile_mode == TileMode::Clamp as u32
                && !stops.is_empty()
                && stops.iter().all(|stop| stop.color[3] >= 1.0)
        }
    }
}

fn shape_brush_stops<'a>(
    tables: &'a RecordTables,
    record: &ShapeRecord,
) -> Option<(Option<&'a BrushRecord>, &'a [GradientStopRecord])> {
    let brush = match record.brush {
        0 => None,
        index => Some(tables.brushes().get(index as usize - 1)?),
    };
    let stops = match brush {
        Some(brush) => {
            let start = brush.stop_start as usize;
            tables
                .stops()
                .get(start..start + brush.stop_count as usize)?
        }
        None => &[],
    };
    Some((brush, stops))
}

fn logical_to_target(logical: cranpose_ui_graphics::Rect, scale: f32, offset: [f32; 2]) -> Rect4 {
    let x0 = logical.x * scale - offset[0];
    let y0 = logical.y * scale - offset[1];
    Rect4 {
        x0,
        y0,
        x1: x0 + logical.width * scale,
        y1: y0 + logical.height * scale,
    }
}

fn push_cover(covers: &mut BoundedList<Rect4, MAX_COVERS>, incoming: Rect4) {
    if covers.len() < MAX_COVERS {
        covers.push(incoming);
        return;
    }
    let incoming_area = incoming.area();
    if let Some((min_idx, min_area)) = covers
        .as_slice()
        .iter()
        .enumerate()
        .map(|(idx, cover)| (idx, cover.area()))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        && incoming_area > min_area
    {
        covers.as_mut_slice()[min_idx] = incoming;
    }
}

#[inline]
fn push_subtract_piece(pieces: &mut [Rect4; MAX_SUBTRACT_PIECES], len: &mut usize, part: Rect4) {
    if *len < MAX_SUBTRACT_PIECES {
        pieces[*len] = part;
        *len += 1;
    } else {
        let last = &mut pieces[MAX_SUBTRACT_PIECES - 1];
        *last = last.union(part);
    }
}

fn subtract_rect(
    rect: Rect4,
    cover: Rect4,
    out: &mut [Rect4; MAX_SUBTRACT_PIECES],
    len: &mut usize,
) {
    let Some(cut) = rect.intersect(cover) else {
        push_subtract_piece(out, len, rect);
        return;
    };
    if cut.y0 > rect.y0 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: rect.y0,
                x1: rect.x1,
                y1: cut.y0,
            },
        );
    }
    if rect.y1 > cut.y1 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: cut.y1,
                x1: rect.x1,
                y1: rect.y1,
            },
        );
    }
    if cut.x0 > rect.x0 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: rect.x0,
                y0: cut.y0,
                x1: cut.x0,
                y1: cut.y1,
            },
        );
    }
    if rect.x1 > cut.x1 {
        push_subtract_piece(
            out,
            len,
            Rect4 {
                x0: cut.x1,
                y0: cut.y0,
                x1: rect.x1,
                y1: cut.y1,
            },
        );
    }
}

fn record_blended(
    raw: Rect4,
    covers: &[Rect4],
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    target_size: (u32, u32),
) {
    if rects.as_slice().iter().any(|rect| rect.contains_rect4(raw)) {
        return;
    }
    // Single pass over covers: bail if any cover contains `raw`, skip
    // subtraction if none intersects `raw`, else start at the first hit.
    // Every subtracted piece stays inside `raw`, so a cover disjoint from
    // `raw` cannot intersect any piece either.
    let mut first_hit = None;
    for (idx, &cover) in covers.iter().enumerate() {
        if raw.intersects(cover) {
            if cover.contains(raw) {
                return;
            }
            if first_hit.is_none() {
                first_hit = Some(idx);
            }
        }
    }
    let Some(first_hit) = first_hit else {
        if let Some(aligned) = align_ccs_rect(raw, target_size) {
            if rects.is_empty() {
                rects.push(aligned);
            } else {
                push_coalesced_rect(rects, aligned, target_size);
            }
        }
        return;
    };
    let mut pieces = [raw; MAX_SUBTRACT_PIECES];
    let mut pieces_len = 1usize;
    let mut next = [raw; MAX_SUBTRACT_PIECES];
    for &cover in &covers[first_hit..] {
        if !raw.intersects(cover) {
            continue;
        }
        let mut next_len = 0usize;
        for &piece in &pieces[..pieces_len] {
            subtract_rect(piece, cover, &mut next, &mut next_len);
        }
        if next_len == 0 {
            return;
        }
        pieces[..next_len].copy_from_slice(&next[..next_len]);
        pieces_len = next_len;
    }
    for &piece in &pieces[..pieces_len] {
        if let Some(aligned) = align_ccs_rect(piece, target_size) {
            push_coalesced_rect(rects, aligned, target_size);
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "coordinates are floored/ceiled and clamped to [0, limit] before conversion"
)]
fn clamp_px(value: f32, limit: u32) -> u32 {
    (value.max(0.0) as u32).min(limit)
}

fn align_ccs_rect(rect: Rect4, (target_w, target_h): (u32, u32)) -> Option<PixelRect> {
    let x0 = clamp_px(rect.x0.floor(), target_w) & !7;
    let y0 = clamp_px(rect.y0.floor(), target_h) & !3;
    let x1 = (clamp_px(rect.x1.ceil(), target_w).saturating_add(7) & !7).min(target_w);
    let y1 = (clamp_px(rect.y1.ceil(), target_h).saturating_add(3) & !3).min(target_h);
    (x1 > x0 && y1 > y0).then_some(PixelRect([x0, y0, x1, y1]))
}

fn absorb_nearby(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    mut incoming: PixelRect,
) -> PixelRect {
    let mut idx = 0;
    while idx < rects.len() {
        let current = rects.as_slice()[idx];
        if incoming.near_or_overlapping(current)
            && incoming.merge_waste(current) <= MAX_COALESCE_WASTE_PX
        {
            incoming = incoming.union(rects.swap_remove(idx));
            idx = 0;
        } else {
            idx += 1;
        }
    }
    incoming
}

fn collapse_overdraw(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    target_size: (u32, u32),
) {
    if rects.len() <= 1 {
        return;
    }
    let slice = rects.as_slice();
    let total_area: u64 = slice.iter().map(|rect| rect.area()).sum();
    let target_area = u64::from(target_size.0) * u64::from(target_size.1);
    if total_area.saturating_mul(4) >= target_area.saturating_mul(3) {
        rects.clear();
        rects.push(PixelRect([0, 0, target_size.0, target_size.1]));
        return;
    }
    let mut bounds = slice[0];
    for &rect in &slice[1..] {
        bounds = bounds.union(rect);
    }
    if bounds.area() <= total_area {
        rects.clear();
        rects.push(bounds);
    }
}

fn push_coalesced_rect(
    rects: &mut BoundedList<PixelRect, MAX_PRE_CLEAR_RECTS>,
    incoming: PixelRect,
    target_size: (u32, u32),
) {
    if rects.as_slice().iter().any(|rect| rect.contains(incoming)) {
        return;
    }
    // Merge nearby rects only when their union adds little dead area, so
    // L-shaped edge strips and rounded-card borders do not collapse back
    // into the covered interior.
    let incoming = absorb_nearby(rects, incoming);
    if rects.len() < MAX_PRE_CLEAR_RECTS {
        rects.push(incoming);
        collapse_overdraw(rects, target_size);
        return;
    }
    let mut best_a = 0usize;
    let mut best_b = rects.len();
    let mut best_waste = u64::MAX;
    let slice = rects.as_slice();
    let count = slice.len();
    for (a, &ra) in slice.iter().enumerate() {
        for (offset, &rb) in slice[a + 1..].iter().enumerate() {
            let waste = ra.merge_waste(rb);
            if waste < best_waste {
                best_waste = waste;
                best_a = a;
                best_b = a + 1 + offset;
            }
        }
        let waste = ra.merge_waste(incoming);
        if waste < best_waste {
            best_waste = waste;
            best_a = a;
            best_b = count;
        }
    }
    if best_b == count {
        let union = rects.swap_remove(best_a).union(incoming);
        let merged = absorb_nearby(rects, union);
        rects.push(merged);
    } else {
        let rb = rects.swap_remove(best_b);
        let ra = rects.swap_remove(best_a);
        let merged = absorb_nearby(rects, ra.union(rb));
        rects.push(merged);
        let next = absorb_nearby(rects, incoming);
        rects.push(next);
    }
    collapse_overdraw(rects, target_size);
}
