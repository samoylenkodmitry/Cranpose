use cranpose_ui_graphics::{
    BrushRecord, GradientStopRecord, RecordTables, ShapeRecordBody, ShapeRecordCurve,
    band_class_segments,
};

use super::{
    BRUSH_CHUNK, DrawnSegment, PLACEMENT_CHUNK, PlacementData, RECORD_CHUNK, RunBufferMode,
    RunDrawCall, STOP_CHUNK,
    occlusion_cut::{OcclusionCut, joined_vertices},
    painted_stops,
};
use crate::{
    idle_pool::{RecentPeak, note_vec_len, shrink_vec_to_peak},
    run_geometry::ShapeFill,
    scene::Placement,
};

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
        self.fill = ShapeFill::default();
        self.cut.open();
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

    pub(super) fn reserve_additional_placements(&mut self, mode: RunBufferMode, additional: usize) {
        self.reserve_placements(mode, self.placements.len().saturating_add(additional));
    }

    pub(super) fn reserve_placements(&mut self, mode: RunBufferMode, runs: usize) {
        let needed = if mode.storage {
            runs
        } else {
            runs.min(PLACEMENT_CHUNK)
        };
        self.peaks.placements.reach(needed as u64);
        if needed > self.placements.capacity() {
            self.placements.reserve(needed - self.placements.len());
        }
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
    pub(super) fn record_count(&self) -> u32 {
        u32::try_from(self.bodies.len()).expect("arena chunk records fit in u32")
    }

    pub(super) fn fits(
        &self,
        mode: RunBufferMode,
        records: usize,
        brushes: usize,
        stops: usize,
    ) -> bool {
        if mode.storage {
            return true;
        }
        self.bodies.len() + records <= RECORD_CHUNK
            && self.brushes.len() + brushes <= BRUSH_CHUNK
            && self.stops.len() + stops <= STOP_CHUNK
            && self.placements.len() < PLACEMENT_CHUNK
    }

    // Adds a draw of the records just laid under `placement`, then cuts what
    // they hide of the fills laid before them.
    #[inline]
    pub(super) fn push_draw(
        &mut self,
        segment: &DrawnSegment,
        placement: u32,
        fill_tracking: FillTracking,
    ) {
        if let Some(last) = self.draws.last_mut()
            && last.absorb(segment)
        {
            if fill_tracking == FillTracking::On {
                let band_class = last.band_class;
                self.record_joined_vertices(band_class, segment);
            }
        } else {
            self.draws.push(RunDrawCall::new(segment));
        }
        let placement_data = &self.placements[placement as usize];
        if let Some(first) = self
            .cut
            .first_eligible(&self.bodies, placement_data, segment)
        {
            let draw_index = self.draws.len() - 1;
            let fill = (fill_tracking == FillTracking::On).then_some(&mut self.fill);
            self.cut.lay(
                (&mut self.bodies, &self.curves, placement_data),
                (&mut self.draws, draw_index),
                (segment, first),
                fill,
            );
        }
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
            if p.snap_anchor.is_none()
                && p.clip.is_none()
                && p.alpha.to_bits() == 1.0f32.to_bits()
                && p.color_filter.is_none()
                && p.data_flags() == 0
            {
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

    // Moves the chunk's draws since its last cut to `out`: the draws after
    // them hide nothing of theirs.
    pub(super) fn take_draws(&mut self, out: &mut Vec<RunDrawCall>) {
        self.peaks.draws.reach(self.draws.len() as u64);
        out.append(&mut self.draws);
        self.cut.clear();
    }

    pub(super) fn map_brush(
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
