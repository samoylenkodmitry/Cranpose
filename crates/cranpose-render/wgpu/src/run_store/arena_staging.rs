use cranpose_ui_graphics::{
    BrushRecord, FRAGMENT_KIND_FILL, GradientStopRecord, Point, RecordTables, ShapeRecordBody,
    ShapeRecordCurve, SliceSide, band_class_segments, slices_of,
};

use super::{
    ArcTrig, ArenaUpload, BRUSH_CHUNK, DrawnSegment, FoldedPlacement, PLACEMENT_CHUNK, PathLayout,
    PlacementData, RunBufferMode, RunDrawCall, STOP_CHUNK,
    draw_call::Paints,
    occlusion_cut::OcclusionCut,
    painted_stops,
    path_row::PathRow,
    record_frame::{frame_strokes, frames_strokes, joined_vertices},
    record_order::{RecordOrder, laid, push},
    table_index,
};
use crate::{
    ablation::Ablation,
    geometry::{SegmentTransform, snap_delta_for_anchor},
    idle_pool::{RecentPeak, note_vec_len, shrink_vec_to_peak},
    run_geometry::ShapeFill,
    scene::{Placement, SnapAnchor, SolidFillDraw},
    shape_pipelines::{DemandedPaint, PipelineDemand},
};

// How many draws back a segment looks for one that it may join.
const LOOKBACK_DRAWS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FillTracking {
    Off,
    On,
}

#[derive(Clone, Copy)]
pub(super) enum SolidOcclusion<'a> {
    Small,
    Check(&'a SolidFillDraw),
}

// Logical key for an unpainted folded placement cached in `ArenaStaging`,
// avoiding `tested_device_clip` and `PlacementData` lookback scans when
// consecutive draws share the same clip/rounding state.
#[derive(Clone, Copy)]
struct CachedFoldedPlacement {
    scale_bits: u32,
    skip: u32,
    flags: u8,
    clip: [u32; 4],
    rounding_rect: [u32; 4],
    rounding_radius: u32,
    index: u32,
}

impl CachedFoldedPlacement {
    #[inline]
    fn of(placement: &Placement, scale_bits: u32, skip: u32, index: u32) -> Self {
        let (rounding_rect, rounding_radius) = placement.rounding_bits();
        Self {
            scale_bits,
            skip,
            flags: placement.raw_flags(),
            clip: placement.clip_bits(),
            rounding_rect,
            rounding_radius,
            index,
        }
    }

    #[inline]
    fn matches(&self, placement: &Placement, scale_bits: u32, skip: u32) -> bool {
        self.scale_bits == scale_bits
            && self.skip == skip
            && self.flags == placement.raw_flags()
            && self.clip == placement.clip_bits()
            && (!placement.has_rounding()
                || (self.rounding_rect, self.rounding_radius) == placement.rounding_bits())
    }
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
    sides: RecentPeak,
}

/// The CPU side of one arena chunk while a pass fills it.
#[derive(Default)]
pub(crate) struct ArenaStaging {
    pub(super) bodies: Vec<ShapeRecordBody>,
    pub(super) curves: Vec<ShapeRecordCurve>,
    pub(super) brushes: Vec<BrushRecord>,
    pub(super) stops: Vec<GradientStopRecord>,
    pub(super) placements: Vec<PlacementData>,
    // Slot 0: plain unclipped (`flags == 0`), slot 1: snapped unclipped
    // (`flags == PLACEMENT_FLAG_HAS_SNAP_ANCHOR`).
    plain_placement: [Option<(u32, u32, u32)>; 2],
    // Two-slot MRU cache for unpainted clipped/rounded folded placements.
    folded_cache: [Option<CachedFoldedPlacement>; 2],
    // Last `(origin_bits, scale_bits, delta)` computed by `snap_delta_for_anchor`.
    last_snap: Option<([u32; 2], u32, Point)>,
    pub(super) brush_map: Vec<u32>,
    painted: Vec<GradientStopRecord>,
    pub(super) draws: Vec<RunDrawCall>,
    order: RecordOrder,
    // The sides of the chunk's path fills. Each names the row of its path in
    // `brushes`.
    pub(super) sides: Vec<SliceSide>,
    // The ranges of `sides` in the buffer's order, which is that of their
    // paths, and how many of them the chunk's last cut saw.
    side_ranges: Vec<std::ops::Range<u32>>,
    laid_sides: u32,
    // `CRANPOSE_ABLATE=grouped_draws`, read as each chunk opens.
    ungrouped: bool,
    pub(crate) fill: ShapeFill,
    pub(super) arcs: bool,
    cut: OcclusionCut,
    peaks: StagingPeaks,
}

// How many of the last placements a folded one is looked up among.
const FOLDED_LOOK_BACK: usize = 8;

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
        note_vec_len(&self.sides, self.sides.capacity(), &mut self.peaks.sides);
    }

    pub(super) fn clear(&mut self) {
        self.note_lens();
        self.arcs = false;
        self.bodies.clear();
        self.curves.clear();
        self.brushes.clear();
        self.stops.clear();
        self.placements.clear();
        self.plain_placement = [None; 2];
        self.folded_cache = [None; 2];
        self.draws.clear();
        self.order.clear();
        self.sides.clear();
        self.side_ranges.clear();
        self.laid_sides = 0;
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
        self.plain_placement = [None; 2];
        self.folded_cache = [None; 2];
        self.brush_map.clear();
        self.painted.clear();
        self.draws.clear();
        self.sides.clear();
        shrink_vec_to_peak(&mut self.bodies, &mut self.peaks.bodies);
        shrink_vec_to_peak(&mut self.curves, &mut self.peaks.curves);
        shrink_vec_to_peak(&mut self.brushes, &mut self.peaks.brushes);
        shrink_vec_to_peak(&mut self.stops, &mut self.peaks.stops);
        shrink_vec_to_peak(&mut self.placements, &mut self.peaks.placements);
        shrink_vec_to_peak(&mut self.brush_map, &mut self.peaks.brush_map);
        shrink_vec_to_peak(&mut self.painted, &mut self.peaks.painted);
        shrink_vec_to_peak(&mut self.draws, &mut self.peaks.draws);
        shrink_vec_to_peak(&mut self.sides, &mut self.peaks.sides);
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.bodies.capacity() * size_of::<ShapeRecordBody>()
            + self.curves.capacity() * size_of::<ShapeRecordCurve>()
            + self.brushes.capacity() * size_of::<BrushRecord>()
            + self.stops.capacity() * size_of::<GradientStopRecord>()
            + self.placements.capacity() * size_of::<PlacementData>()
            + self.sides.capacity() * size_of::<SliceSide>()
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
        table_index(self.bodies.len())
    }

    #[inline]
    pub(super) fn side_count(&self) -> u32 {
        table_index(self.sides.len())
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

    // The tables as a buffer takes them.
    pub(super) fn tables(&self) -> ArenaUpload<'_> {
        ArenaUpload {
            tables: [
                bytemuck::cast_slice(&self.bodies),
                bytemuck::cast_slice(&self.curves),
                bytemuck::cast_slice(&self.brushes),
                bytemuck::cast_slice(&self.stops),
                bytemuck::cast_slice(&self.placements),
            ],
            records: self.order.ranges(),
            sides: &self.sides,
            side_order: &self.side_ranges,
        }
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
    ) -> Option<(usize, Paints)> {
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
        Some((found, self.draws[found].take(segment)))
    }

    // The index of the draw that takes the records of `segment`, and whether
    // it paints with a pipeline that it did not need before.
    #[inline]
    fn draw_of(
        &mut self,
        segment: &DrawnSegment,
        fill_tracking: FillTracking,
        oldest: &mut dyn FnMut() -> usize,
    ) -> (usize, Paints) {
        let older = if self
            .draws
            .last()
            .is_some_and(|last| last.follows_kind_of(segment))
        {
            self.join_older(segment, oldest)
        } else {
            None
        };
        let last = self.draws.len().wrapping_sub(1);
        let taken = older.or_else(|| {
            let paints = self.draws.last_mut()?.absorb(segment)?;
            Some((last, paints))
        });
        let Some((draw, paints)) = taken else {
            let draw = RunDrawCall::new(segment, self.draws.last());
            self.draws.push(draw);
            return (self.draws.len() - 1, Paints::Anew);
        };
        if fill_tracking == FillTracking::On {
            let band_class = self.draws[draw].band_class;
            self.record_joined_vertices(band_class, segment);
        }
        (draw, paints)
    }

    // Adds the records just laid under `placement` to a draw, draws their
    // strokes as frames, then cuts what their fills hide of those laid before
    // them. `oldest` gives the oldest draw since the chunk's last cut that
    // they may join, and `pipelines` takes what the draw needs beyond what it
    // needed before. Returns the draw's index.
    #[inline]
    pub(super) fn push_draw(
        &mut self,
        segment: &DrawnSegment,
        placement: u32,
        fill_tracking: FillTracking,
        (pipelines, oldest): (&mut PipelineDemand, &mut dyn FnMut() -> usize),
    ) -> usize {
        let (draw, paints) = self.draw_of(segment, fill_tracking, oldest);
        if paints == Paints::Anew {
            pipelines.add(DemandedPaint {
                key: segment.key,
                occluders: segment.occluders,
            });
        }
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

    #[inline]
    pub(super) fn push_solid_draw(
        &mut self,
        key: crate::render::ShapePipelineKey,
        records_start: u32,
        placement: u32,
        fill_tracking: FillTracking,
        occlusion: SolidOcclusion<'_>,
        demand: (&mut PipelineDemand, &mut dyn FnMut() -> usize),
    ) -> usize {
        if matches!(occlusion, SolidOcclusion::Small)
            && let Some(last) = self.draws.last_mut()
            && last.can_absorb_small_solid(key, records_start)
        {
            debug_assert!(
                last.sides.is_empty(),
                "solid fill pipeline draw has no path sides"
            );
            last.records.end = records_start + 1;
            let band_class = last.band_class;
            let draw = self.draws.len() - 1;
            if fill_tracking == FillTracking::On && band_class != 0 {
                let drawn = DrawnSegment {
                    key,
                    band_class: 0,
                    records: records_start..records_start + 1,
                    sides: 0..0,
                    occluders: false,
                    kinds: 1 << FRAGMENT_KIND_FILL,
                    arc_trig: ArcTrig::Written,
                };
                self.record_joined_vertices(band_class, &drawn);
            }
            return draw;
        }
        self.push_solid_draw_slow(
            key,
            records_start,
            placement,
            fill_tracking,
            occlusion,
            demand,
        )
    }

    #[inline(never)]
    fn push_solid_draw_slow(
        &mut self,
        key: crate::render::ShapePipelineKey,
        records_start: u32,
        placement: u32,
        fill_tracking: FillTracking,
        occlusion: SolidOcclusion<'_>,
        demand: (&mut PipelineDemand, &mut dyn FnMut() -> usize),
    ) -> usize {
        let occluders = match occlusion {
            SolidOcclusion::Small => false,
            SolidOcclusion::Check(solid) => solid.occludes(),
        };
        let drawn = DrawnSegment {
            key,
            band_class: 0,
            records: records_start..records_start + 1,
            sides: 0..0,
            occluders,
            kinds: 1 << FRAGMENT_KIND_FILL,
            arc_trig: ArcTrig::Written,
        };
        self.push_draw(&drawn, placement, fill_tracking, demand)
    }

    #[cold]
    #[inline(never)]
    fn record_joined_vertices(&mut self, band_class: u8, segment: &DrawnSegment) {
        self.fill.vertices += joined_vertices(band_class, segment.band_class, &segment.records);
    }

    #[inline]
    fn cached_snapped_offset(&mut self, placement: &Placement, root_scale: f32) -> Point {
        if !placement.has_snap_anchor() {
            return placement.offset;
        }
        let origin = placement.snap_origin();
        let ox = origin.x.to_bits();
        let oy = origin.y.to_bits();
        if ((ox | oy) & 0x7fff_ffff) == 0 {
            return placement.offset;
        }
        let scale_bits = root_scale.to_bits();
        let delta = if let Some(([cx, cy], cs, delta)) = self.last_snap
            && cx == ox
            && cy == oy
            && cs == scale_bits
        {
            delta
        } else {
            let delta = snap_delta_for_anchor(SnapAnchor::rigid(origin), root_scale);
            self.last_snap = Some(([ox, oy], scale_bits, delta));
            delta
        };
        Point::new(placement.offset.x + delta.x, placement.offset.y + delta.y)
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn prepare_folded_placement(
        &mut self,
        placement: &Placement,
        root_scale: f32,
        skip: u32,
    ) -> (u32, Point) {
        let idx = if placement.is_unclipped_unpainted() {
            self.plain_zero_placement(root_scale, skip, placement.has_snap_anchor())
        } else if placement.has_no_effects() {
            self.cached_folded_placement(placement, root_scale, skip)
        } else {
            self.folded_placement(placement, root_scale, skip)
        };
        (idx, self.cached_snapped_offset(placement, root_scale))
    }

    #[inline]
    fn cached_folded_placement(
        &mut self,
        placement: &Placement,
        root_scale: f32,
        skip: u32,
    ) -> u32 {
        let scale_bits = root_scale.to_bits();
        if let Some(cached) = self.folded_cache[0]
            && cached.matches(placement, scale_bits, skip)
        {
            return cached.index;
        }
        if let Some(cached) = self.folded_cache[1]
            && cached.matches(placement, scale_bits, skip)
        {
            self.folded_cache.swap(0, 1);
            return cached.index;
        }
        let idx = self.folded_placement(placement, root_scale, skip);
        self.folded_cache[1] = self.folded_cache[0];
        self.folded_cache[0] = Some(CachedFoldedPlacement::of(placement, scale_bits, skip, idx));
        idx
    }

    #[inline]
    pub(super) fn prepare_solid_placement(
        &mut self,
        placement: &Placement,
        (root_scale, turn, shift, skip): (f32, &SegmentTransform, [f32; 2], u32),
    ) -> (u32, Option<Point>) {
        if turn.is_identity() && ((shift[0].to_bits() | shift[1].to_bits()) & 0x7fff_ffff) == 0 {
            let (idx, offset) = self.prepare_folded_placement(placement, root_scale, skip);
            return (idx, Some(offset));
        }
        let data = PlacementData::of(placement, root_scale, *turn, shift);
        (self.push_placement(data.with_depth_skip(skip)), None)
    }

    #[inline]
    fn push_placement(&mut self, placement: PlacementData) -> u32 {
        let index = table_index(self.placements.len());
        self.placements.push(placement);
        index
    }

    #[inline]
    pub(super) fn prepare_placement(
        &mut self,
        run: &crate::scene::RunDraw,
        (root_scale, turn, shift, skip): (f32, SegmentTransform, [f32; 2], u32),
    ) -> (u32, Option<Point>) {
        if super::retained::can_fold_plain_run(run, turn, shift) {
            let (idx, offset) = self.prepare_folded_placement(&run.placement, root_scale, skip);
            return (idx, Some(offset));
        }
        let data = PlacementData::of(&run.placement, root_scale, turn, shift);
        let idx = self.push_placement(data.with_depth_skip(skip));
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
        (offset, root_scale, band_class): (Point, f32, u8),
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
                self.fill
                    .add_recorded(tables, index, (offset, root_scale), class_segments);
            }
        }
    }

    // The body of the record of `run` at `index` with its brush moved into the
    // chunk's table, unless that has no room.
    #[inline]
    fn mapped_body(
        &mut self,
        run: &crate::scene::RunDraw,
        index: usize,
        mode: RunBufferMode,
        placement: u32,
    ) -> Option<ShapeRecordBody> {
        let tables = run.tables();
        let mut body = tables.shapes.bodies()[index];
        if body.brush != 0 {
            let source = (body.brush - 1) as usize;
            body.brush = self.map_brush(tables, &run.placement, mode, source)?;
        }
        body.placement = placement;
        Some(body)
    }

    // Copies the records of `run` in `range`, whose brushes move into the
    // chunk's table, until one finds no room there. They are paths where
    // `paths` tells how the chunk lays them out. Returns how many records it
    // copied.
    pub(super) fn extend_brushed(
        &mut self,
        run: &crate::scene::RunDraw,
        range: std::ops::Range<usize>,
        (root_scale, band_class, paths): (f32, u8, Option<PathLayout>),
        (mode, fill_tracking, placement_index): (RunBufferMode, FillTracking, u32),
    ) -> u32 {
        let tables = run.tables();
        let class_segments =
            (mode.storage && paths.is_none()).then(|| band_class_segments(band_class));
        let mut taken = 0;
        for index in range {
            let Some(body) = self.mapped_body(run, index, mode, placement_index) else {
                break;
            };
            let curve = &tables.shapes.curves()[index];
            if let Some(layout) = paths {
                // A path takes a row of the brush table.
                if !mode.storage && self.brushes.len() >= BRUSH_CHUNK {
                    break;
                }
                let sides = &tables.shapes.sides()[body.path_sides()];
                match layout {
                    PathLayout::Sides => self.push_path(body, curve, sides),
                    PathLayout::Records => {
                        for slice in slices_of(sides) {
                            self.bodies.push(body.slice(&slice));
                            self.curves.push(curve.slice(&slice));
                        }
                    }
                }
            } else {
                self.bodies.push(body);
                self.curves.push(*curve);
            }
            if fill_tracking == FillTracking::On {
                self.fill.add_recorded(
                    tables,
                    index,
                    (run.placement.offset, root_scale),
                    class_segments,
                );
            }
            taken += 1;
        }
        taken
    }

    #[inline]
    fn push_path(&mut self, body: ShapeRecordBody, curve: &ShapeRecordCurve, sides: &[SliceSide]) {
        let row = table_index(self.brushes.len());
        self.brushes
            .push(PathRow::of(&body, curve, self.record_count()).into());
        let start = table_index(self.sides.len());
        self.sides
            .extend(sides.iter().map(|side| side.of_path(row)));
        self.bodies
            .push(body.with_path_sides(start..table_index(self.sides.len())));
        self.curves.push(*curve);
    }

    // Moves the chunk's draws since its last cut to `out`: the draws after
    // them hide nothing of theirs.
    pub(super) fn take_draws(&mut self, out: &mut Vec<RunDrawCall>) {
        self.peaks.draws.reach(self.draws.len() as u64);
        let end = self.record_count();
        let side_end = self.side_count();
        let sides = std::mem::replace(&mut self.laid_sides, side_end)..side_end;
        if sides.is_empty() {
            self.order.cut(&mut self.draws, end, &mut |_, _| {});
        } else {
            self.cut_paths(end, sides);
        }
        out.append(&mut self.draws);
        self.cut.clear();
    }

    // Lays the records up to `end` in the order of their draws, and `sides`,
    // those of the paths among them, after their paths.
    fn cut_paths(&mut self, end: u32, sides: std::ops::Range<u32>) {
        let mut place = sides.start;
        for draw in &mut self.draws {
            let count = draw.sides.end - draw.sides.start;
            if count > 0 {
                draw.sides = place..place + count;
                place += count;
            }
        }
        if !self.order.moves() {
            push(&mut self.side_ranges, sides);
        }
        let (bodies, rows, ranges) = (&self.bodies, &mut self.brushes, &mut self.side_ranges);
        let of_paths = &self.sides;
        self.order.cut(&mut self.draws, end, &mut |records, place| {
            let records = &bodies[records.start as usize..records.end as usize];
            // A draw of paths holds nothing else.
            let ([first, .., last] | [first @ last]) = records else {
                return;
            };
            if !first.is_path() {
                return;
            }
            let sides = first.path_sides().start..last.path_sides().end;
            push(ranges, table_index(sides.start)..table_index(sides.end));
            for (body, instance) in records.iter().zip(place..) {
                let row = of_paths[body.path_sides().start].path();
                let row: &mut PathRow = bytemuck::cast_mut(&mut rows[row as usize]);
                row.instance = instance;
            }
        });
    }

    // Lays the records of the tables where the buffer would hold them.
    #[cold]
    pub(super) fn lay_in_order(&mut self) {
        if self.order.ranges().len() <= 1 {
            return;
        }
        self.bodies = laid(self.order.ranges(), &self.bodies);
        self.curves = laid(self.order.ranges(), &self.curves);
        self.order.settle();
        if self.sides.is_empty() {
            return;
        }
        self.sides = laid(&self.side_ranges, &self.sides);
        self.side_ranges.clear();
        push(&mut self.side_ranges, 0..self.laid_sides);
        let mut start = 0;
        for body in self.bodies.iter_mut().filter(|body| body.is_path()) {
            let end = start + table_index(body.path_sides().len());
            *body = body.with_path_sides(start..end);
            start = end;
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

    fn plain_zero_placement(&mut self, root_scale: f32, skip: u32, snapped: bool) -> u32 {
        let slot = usize::from(snapped);
        let scale_bits = root_scale.to_bits();
        if let Some((s, k, idx)) = self.plain_placement[slot]
            && s == scale_bits
            && k == skip
        {
            return idx;
        }
        let idx = table_index(self.placements.len());
        let data = if snapped {
            PlacementData::plain_snapped_zero(root_scale, skip)
        } else {
            PlacementData::plain_zero(root_scale, skip)
        };
        self.placements.push(data);
        self.plain_placement[slot] = Some((scale_bits, skip, idx));
        idx
    }

    // The entry of `placement` for records that carry its offset: one of the
    // last entries, or a new one.
    #[inline(never)]
    fn folded_placement(&mut self, placement: &Placement, root_scale: f32, skip: u32) -> u32 {
        let folded = FoldedPlacement::of(placement, root_scale, skip);
        let first = self.placements.len().saturating_sub(FOLDED_LOOK_BACK);
        let same = self.placements[first..]
            .iter()
            .rposition(|placement| folded.is(placement));
        if let Some(at) = same {
            return table_index(first + at);
        }
        let idx = table_index(self.placements.len());
        self.placements.push(folded.data());
        idx
    }
}
