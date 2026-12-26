use cranpose_ui_graphics::{
    BrushRecord, GradientStopRecord, RecordTables, ShapeRecordBody, ShapeRecordCurve,
    band_class_segments,
};

use super::{
    BRUSH_CHUNK, DrawnSegment, PLACEMENT_CHUNK, PlacementData, RunBufferMode, RunDrawCall,
    STOP_CHUNK,
    occlusion_cut::OcclusionCut,
    painted_stops,
    record_frame::{frame_strokes, frames_strokes, joined_vertices},
    record_order::RecordOrder,
};
use crate::{
    ablation::Ablation,
    idle_pool::{RecentPeak, note_vec_len, shrink_vec_to_peak},
    run_geometry::ShapeFill,
    scene::Placement,
};

// How many draws back a segment looks for one that it may join.
const LOOKBACK_DRAWS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FillTracking {
    Off,
    On,
}

#[derive(Default)]
struct StagingPeaks {
    bodies: RecentPeak,
    curves: RecentPeak,
    brushes: RecentPeak,
    stops: RecentPeak,
    placements: RecentPeak,
    brush_map: RecentPeak,
    painted: RecentPeak,
    draws: RecentPeak,
}

/// The CPU side of one arena chunk while a pass fills it.
#[derive(Default)]
pub(crate) struct ArenaStaging {
    pub(super) bodies: Vec<ShapeRecordBody>,
    pub(super) curves: Vec<ShapeRecordCurve>,
    pub(super) brushes: Vec<BrushRecord>,
    pub(super) stops: Vec<GradientStopRecord>,
    pub(super) placements: Vec<PlacementData>,
    pub(super) plain_placement: Option<(u32, u32, u32)>,
    pub(super) brush_map: Vec<u32>,
    painted: Vec<GradientStopRecord>,
    pub(super) draws: Vec<RunDrawCall>,
    order: RecordOrder,
    // `CRANPOSE_ABLATE=grouped_draws`, read as each chunk opens.
    ungrouped: bool,
    pub(crate) fill: ShapeFill,
    pub(super) arcs: bool,
    cut: OcclusionCut,
    peaks: StagingPeaks,
}

impl ArenaStaging {
    pub(super) fn note_lens(&mut self) {
        note_vec_len(&self.bodies, self.bodies.capacity(), &mut self.peaks.bodies);
        note_vec_len(&self.curves, self.curves.capacity(), &mut self.peaks.curves);
        note_vec_len(
            &self.brushes,
            self.brushes.capacity(),
            &mut self.peaks.brushes,
        );
        note_vec_len(&self.stops, self.stops.capacity(), &mut self.peaks.stops);
        note_vec_len(
            &self.placements,
            self.placements.capacity(),
            &mut self.peaks.placements,
        );
        note_vec_len(
            &self.brush_map,
            self.brush_map.capacity(),
            &mut self.peaks.brush_map,
        );
        note_vec_len(
            &self.painted,
            self.painted.capacity(),
            &mut self.peaks.painted,
        );
        note_vec_len(&self.draws, self.draws.capacity(), &mut self.peaks.draws);
    }

    pub(super) fn clear(&mut self) {
        self.note_lens();
        self.arcs = false;
        self.bodies.clear();
        self.curves.clear();
        self.brushes.clear();
        self.stops.clear();
        self.placements.clear();
        self.plain_placement = None;
        self.draws.clear();
        self.order.clear();
        self.fill = ShapeFill::default();
        let ablation = Ablation::current();
        self.cut.open(ablation.occlusion_cut);
        self.ungrouped = ablation.grouped_draws;
    }

    pub(super) fn end_frame(&mut self) {
        self.note_lens();
        self.bodies.clear();
        self.curves.clear();
        self.brushes.clear();
        self.stops.clear();
        self.placements.clear();
        self.brush_map.clear();
        self.painted.clear();
        self.draws.clear();
        shrink_vec_to_peak(&mut self.bodies, &mut self.peaks.bodies);
        shrink_vec_to_peak(&mut self.curves, &mut self.peaks.curves);
        shrink_vec_to_peak(&mut self.brushes, &mut self.peaks.brushes);
        shrink_vec_to_peak(&mut self.stops, &mut self.peaks.stops);
        shrink_vec_to_peak(&mut self.placements, &mut self.peaks.placements);
        shrink_vec_to_peak(&mut self.brush_map, &mut self.peaks.brush_map);
        shrink_vec_to_peak(&mut self.painted, &mut self.peaks.painted);
        shrink_vec_to_peak(&mut self.draws, &mut self.peaks.draws);
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.bodies.capacity() * size_of::<ShapeRecordBody>()
            + self.curves.capacity() * size_of::<ShapeRecordCurve>()
            + self.brushes.capacity() * size_of::<BrushRecord>()
            + self.stops.capacity() * size_of::<GradientStopRecord>()
            + self.placements.capacity() * size_of::<PlacementData>()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    #[inline]
    pub(super) fn needs_reserve(&self) -> bool {
        self.bodies.capacity() == 0
    }

    pub(super) fn reserve_records(&mut self, records: usize) {
        if records > 0 && self.bodies.is_empty() {
            self.bodies.reserve(records);
            self.curves.reserve(records);
        }
    }

    #[inline]
    pub(super) fn record_count(&self) -> u32 {
        u32::try_from(self.bodies.len()).expect("arena chunk records fit in u32")
    }

    pub(super) fn fits(&self, mode: RunBufferMode, brushes: usize, stops: usize) -> bool {
        if mode.storage {
            return true;
        }
        self.brushes.len() + brushes <= BRUSH_CHUNK
            && self.stops.len() + stops <= STOP_CHUNK
            && self.placements.len() < PLACEMENT_CHUNK
    }

    // The first record since the chunk's last cut.
    pub(super) fn window(&self) -> u32 {
        self.order.window()
    }

    // The ranges of the record tables in the order of the buffer.
    pub(super) fn ranges(&self) -> &[std::ops::Range<u32>] {
        self.order.ranges()
    }

    // The draw since the chunk's last cut that `segment` joins out of order,
    // which moves its records there. It is the oldest one with its pipeline
    // from the draw that `oldest` names on: the draws after that one share no
    // pixel with the segment.
    #[inline(never)]
    fn join_older(
        &mut self,
        segment: &DrawnSegment,
        oldest: &mut dyn FnMut() -> usize,
    ) -> Option<usize> {
        if self.ungrouped {
            return None;
        }
        let last = self.draws.len() - 1;
        let back = self.draws.len().saturating_sub(LOOKBACK_DRAWS);
        let mut found = back;
        while found < last && !self.draws[found].takes(segment) {
            found += 1;
        }
        if found < last {
            found = found.max(oldest()).min(last);
            while found < last && !self.draws[found].takes(segment) {
                found += 1;
            }
        }
        // The last draw takes the records that follow its own as they stand.
        if found == last
            && (self.draws[last].records.end == segment.records.start
                || !self.draws[last].takes(segment))
        {
            return None;
        }
        self.order.join(found, segment.records.clone());
        self.draws[found].take(segment);
        Some(found)
    }

    // The index of the draw that takes the records of `segment`.
    #[inline]
    fn draw_of(
        &mut self,
        segment: &DrawnSegment,
        fill_tracking: FillTracking,
        oldest: &mut dyn FnMut() -> usize,
    ) -> usize {
        let joined = if self
            .draws
            .last()
            .is_some_and(|last| last.follows_kind_of(segment))
        {
            self.join_older(segment, oldest)
        } else {
            None
        };
        let last = self.draws.len().wrapping_sub(1);
        let draw = match joined {
            Some(draw) => draw,
            None if self
                .draws
                .last_mut()
                .is_some_and(|last| last.absorb(segment)) =>
            {
                last
            }
            None => {
                let draw = RunDrawCall::new(segment, self.draws.last());
                self.draws.push(draw);
                return self.draws.len() - 1;
            }
        };
        if fill_tracking == FillTracking::On {
            let band_class = self.draws[draw].band_class;
            self.record_joined_vertices(band_class, segment);
        }
        draw
    }

    // Adds the records just laid under `placement` to a draw, draws their
    // strokes as frames, then cuts what their fills hide of those laid before
    // them. `oldest` gives the oldest draw since the chunk's last cut that
    // they may join. Returns the draw's index.
    #[inline]
    pub(super) fn push_draw(
        &mut self,
        segment: &DrawnSegment,
        placement: u32,
        fill_tracking: FillTracking,
        oldest: &mut dyn FnMut() -> usize,
    ) -> usize {
        let draw = self.draw_of(segment, fill_tracking, oldest);
        let placement_data = &self.placements[placement as usize];
        if frames_strokes(segment, placement_data) && !self.cut.left_out {
            frame_strokes(
                (&mut self.bodies, &self.curves, placement_data),
                segment,
                &mut self.draws[draw],
                (fill_tracking == FillTracking::On).then_some(&mut self.fill),
            );
        }
        if let Some(first) = self
            .cut
            .first_eligible(&self.bodies, placement_data, segment)
        {
            let fill = (fill_tracking == FillTracking::On).then_some(&mut self.fill);
            self.cut.lay(
                (&mut self.bodies, &self.curves, placement_data),
                (&mut self.draws, draw),
                (segment, first),
                fill,
            );
        }
        draw
    }

    #[cold]
    #[inline(never)]
    fn record_joined_vertices(&mut self, band_class: u8, segment: &DrawnSegment) {
        self.fill.vertices += joined_vertices(band_class, segment.band_class, &segment.records);
    }

    #[inline]
    pub(super) fn prepare_placement(
        &mut self,
        run: &crate::scene::RunDraw,
        (root_scale, turn, shift, skip): (f32, crate::geometry::SegmentTransform, [f32; 2], u32),
    ) -> (u32, Option<cranpose_ui_graphics::Point>) {
        if super::retained::can_fold_plain_run(run, turn, shift) {
            let p = &run.placement;
            if p.is_plain_unclipped() {
                let idx = self.plain_zero_placement(root_scale, skip);
                return (idx, Some(p.offset));
            }
            let mut candidate = PlacementData::of(p, root_scale, turn, shift).with_depth_skip(skip);
            let fold_offset = cranpose_ui_graphics::Point {
                x: candidate.offset[0],
                y: candidate.offset[1],
            };
            candidate.offset = [0.0, 0.0];
            // Solid non-gradient records never sample `dither_origin`.
            candidate.dither_origin = [0.0, 0.0];
            let idx = self.dedup_folded_placement(candidate);
            return (idx, Some(fold_offset));
        }
        let idx = self.placements.len() as u32;
        let placement = PlacementData::of(&run.placement, root_scale, turn, shift);
        self.placements.push(placement.with_depth_skip(skip));
        let brushes = run.tables().brushes();
        if !brushes.is_empty() {
            self.brush_map.clear();
            self.brush_map.resize(brushes.len(), u32::MAX);
        }
        (idx, None)
    }

    #[inline]
    pub(super) fn extend_plain(
        &mut self,
        tables: &RecordTables,
        range: std::ops::Range<usize>,
        placement_index: u32,
    ) {
        self.bodies
            .extend(
                tables.shapes.bodies()[range.clone()]
                    .iter()
                    .map(|&body| ShapeRecordBody {
                        placement: placement_index,
                        ..body
                    }),
            );
        self.curves
            .extend_from_slice(&tables.shapes.curves()[range]);
    }

    #[inline]
    pub(super) fn extend_folded(
        &mut self,
        tables: &RecordTables,
        range: std::ops::Range<usize>,
        (offset, root_scale, band_class): (cranpose_ui_graphics::Point, f32, u8),
        (storage, fill_tracking, placement_index): (bool, FillTracking, u32),
    ) {
        let (ox, oy) = (offset.x, offset.y);
        self.bodies
            .extend(
                tables.shapes.bodies()[range.clone()]
                    .iter()
                    .map(|&body| ShapeRecordBody {
                        rect: [
                            body.rect[0] + ox,
                            body.rect[1] + oy,
                            body.rect[2],
                            body.rect[3],
                        ],
                        placement: placement_index,
                        ..body
                    }),
            );
        self.curves
            .extend_from_slice(&tables.shapes.curves()[range.clone()]);
        if fill_tracking == FillTracking::On {
            let class_segments = storage.then(|| band_class_segments(band_class));
            for index in range {
                self.fill.add_record(
                    &tables.shapes.get(index).expect("recorded shape index"),
                    offset,
                    root_scale,
                    class_segments,
                );
            }
        }
    }

    // Copies the records of `run` in `range`, whose brushes move into the
    // chunk's table, until one finds no room there. Returns how many records
    // it copied.
    pub(super) fn extend_brushed(
        &mut self,
        run: &crate::scene::RunDraw,
        range: std::ops::Range<usize>,
        (root_scale, band_class): (f32, u8),
        (mode, fill_tracking, placement_index): (RunBufferMode, FillTracking, u32),
    ) -> u32 {
        let tables = run.tables();
        let class_segments = mode.storage.then(|| band_class_segments(band_class));
        let mut taken = 0;
        for index in range {
            let mut body = tables.shapes.bodies()[index];
            if body.brush != 0 {
                let source = (body.brush - 1) as usize;
                let Some(mapped) = self.map_brush(tables, &run.placement, mode, source) else {
                    break;
                };
                body.brush = mapped;
            }
            body.placement = placement_index;
            self.bodies.push(body);
            self.curves.push(tables.shapes.curves()[index]);
            if fill_tracking == FillTracking::On {
                self.fill.add_record(
                    &tables.shapes.get(index).expect("recorded shape index"),
                    run.placement.offset,
                    root_scale,
                    class_segments,
                );
            }
            taken += 1;
        }
        taken
    }

    // Moves the chunk's draws since its last cut to `out`: the draws after
    // them hide nothing of theirs.
    pub(super) fn take_draws(&mut self, out: &mut Vec<RunDrawCall>) {
        self.peaks.draws.reach(self.draws.len() as u64);
        let end = self.record_count();
        self.order.cut(&mut self.draws, end);
        out.append(&mut self.draws);
        self.cut.clear();
    }

    // Lays the records of the tables where the buffer would hold them.
    #[cold]
    pub(super) fn lay_in_order(&mut self) {
        if self.order.ranges().len() > 1 {
            self.bodies = self.order.laid(&self.bodies);
            self.curves = self.order.laid(&self.curves);
            self.order.settle();
        }
    }

    fn map_brush(
        &mut self,
        tables: &RecordTables,
        placement: &Placement,
        mode: RunBufferMode,
        source: usize,
    ) -> Option<u32> {
        let storage = mode.storage;
        let mapped = self.brush_map[source];
        if mapped != u32::MAX {
            return Some(mapped);
        }
        let brush = tables.brushes()[source];
        let stop_range = brush.stop_start as usize..(brush.stop_start + brush.stop_count) as usize;
        if !storage
            && (self.brushes.len() >= BRUSH_CHUNK
                || self.stops.len() + brush.stop_count as usize > STOP_CHUNK)
        {
            return None;
        }
        painted_stops(&tables.stops()[stop_range], placement, &mut self.painted);
        let stop_start = self.stops.len() as u32;
        self.stops.extend_from_slice(&self.painted);
        self.brushes.push(BrushRecord {
            stop_start,
            ..brush
        });
        let index = self.brushes.len() as u32;
        self.brush_map[source] = index;
        Some(index)
    }

    pub(super) fn plain_zero_placement(&mut self, root_scale: f32, skip: u32) -> u32 {
        let scale_bits = root_scale.to_bits();
        if let Some((s, k, idx)) = self.plain_placement
            && s == scale_bits
            && k == skip
        {
            return idx;
        }
        let idx = u32::try_from(self.placements.len()).expect("placement index fits u32");
        self.placements
            .push(PlacementData::plain_zero(root_scale, skip));
        self.plain_placement = Some((scale_bits, skip, idx));
        idx
    }

    fn dedup_folded_placement(&mut self, candidate: PlacementData) -> u32 {
        let candidate_bytes = bytemuck::bytes_of(&candidate);
        for (i, existing) in self.placements.iter().enumerate().rev().take(8) {
            if bytemuck::bytes_of(existing) == candidate_bytes {
                return u32::try_from(i).expect("placement index fits u32");
            }
        }
        let idx = u32::try_from(self.placements.len()).expect("placement index fits u32");
        self.placements.push(candidate);
        idx
    }
}
