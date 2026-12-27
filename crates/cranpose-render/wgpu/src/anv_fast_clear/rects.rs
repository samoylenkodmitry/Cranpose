use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, BlendMode, BrushRecord,
    GradientStopRecord, Point, RECORD_KIND_RECT, RecordLane, RecordTables, ShapeRecord, TileMode,
};

#[path = "rect_collector.rs"]
mod rect_collector;

pub(super) use rect_collector::MAX_PRE_CLEAR_RECTS;
use rect_collector::{PreClearRects, Rect4, RectCollector};

use crate::{
    draw_pass::{
        FirstRun, PassSegment, PassSegments, ResolvedComposite, ResolvedCompositeKind,
        SegmentLayout, op_draw_bounds,
    },
    geometry::{device_rect, snap_delta_for_anchor},
    run_geometry::device_shape_edges,
    scene::DrawOpKind,
};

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
            collector.clear_covers();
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
    collector.into_rects()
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
    collector.reset_budget();
    let mut oi = 0usize;
    let mut ci = 0usize;
    while oi < segment.ops.len() || ci < segment.composites.len() {
        if collector.covers_all(seg_clip) || collector.rects_cover_all(seg_clip) {
            break;
        }
        if !collector.take_budget(seg_clip) {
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

struct RunContext {
    scale: f32,
    offset: [f32; 2],
    canonicalize: bool,
    run_offset: Point,
    run_clip: Option<Rect4>,
    run_clip_inner: Option<Rect4>,
    seg_clip: Rect4,
}

impl RunContext {
    fn new(
        segment: &PassSegment<'_>,
        placement: &crate::scene::Placement,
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
            scale,
            offset,
            canonicalize,
            run_offset,
            run_clip,
            run_clip_inner,
            seg_clip,
        }
    }

    fn inspect_shape(
        &self,
        tables: Option<&RecordTables>,
        record: &ShapeRecord,
        collector: &mut RectCollector,
    ) {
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
        if is_opaque_rect(tables, record, blend) {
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
    let ctx = RunContext::new(segment, placement, seg_clip);
    let Some(run) = run else {
        if drawn_range.start < 1 {
            let record = segment.scene.solid_fill(index).shape_record();
            ctx.inspect_shape(None, &record, collector);
        }
        return;
    };
    let tables = run.tables();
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
                if !inspect_shape_range(&ctx, tables, rec_seg.start, seg_start, active, collector) {
                    record_op_fallback(segment, op, seg_clip, &mut recorded_fallback, collector);
                }
                if collector.budget_exhausted() {
                    break;
                }
            }
        }
    }
}

fn inspect_shape_range(
    ctx: &RunContext,
    tables: &RecordTables,
    seg_shape_start: u32,
    seg_start: u32,
    active: std::ops::Range<u32>,
    collector: &mut RectCollector,
) -> bool {
    let mut all_present = true;
    for ord in active {
        if !collector.take_budget(ctx.seg_clip) {
            return true;
        }
        let rec_idx = seg_shape_start + (ord - seg_start);
        match tables.shapes.get(rec_idx as usize) {
            Some(record) => ctx.inspect_shape(Some(tables), &record, collector),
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
