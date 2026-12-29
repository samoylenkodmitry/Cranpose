use cranpose_ui_graphics::{RecordSegment, band_class_segments, strip_indices};

use super::{
    ArcTrigFill, RunBufferMode, active_fill, record_frame, segment_holds_arcs, table_index,
};
use crate::{render::ShapePipelineKey, scene::RunDraw, shape_pipelines::DemandedPaint};

pub(super) const JOINED_PLAIN_RECORDS: u32 = 16;

// Whether the arcs of a draw have the trigonometry that their fill writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArcTrig {
    Written,
    // The fill still compiles, so the draw takes fallback triangles whatever
    // pipeline it has.
    Awaited,
}

impl ArcTrig {
    pub(super) fn of(
        mode: RunBufferMode,
        fill: Option<&ArcTrigFill>,
        segment: &RecordSegment,
    ) -> Self {
        if segment_holds_arcs(segment)
            && active_fill(mode, fill).is_some_and(ArcTrigFill::asked_while_compiling)
        {
            Self::Awaited
        } else {
            Self::Written
        }
    }
}

// How the path fills of an arena draw lie in its chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathLayout {
    // Each path a row of the brush table and its slices the sides around
    // them.
    Sides,
    // Each slice a record, for the browser's one pipeline that draws every
    // kind of record while a draw's own compiles.
    Records,
}

#[derive(Clone, Debug)]
pub(super) struct DrawnSegment {
    pub(super) key: ShapePipelineKey,
    pub(super) band_class: u8,
    pub(super) records: std::ops::Range<u32>,
    pub(super) sides: std::ops::Range<u32>,
    pub(super) occluders: bool,
    pub(super) kinds: u8,
    pub(super) arc_trig: ArcTrig,
}

// Whether a draw that took a segment needs a pipeline that it did not need
// before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Paints {
    AsBefore,
    Anew,
}

// How many instances a draw takes: the sides of its path fills, or its records.
fn instance_count(records: &std::ops::Range<u32>, sides: &std::ops::Range<u32>) -> u32 {
    let instances = if sides.is_empty() { records } else { sides };
    instances.end - instances.start
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunDrawCall {
    pub(crate) key: ShapePipelineKey,
    pub(crate) band_class: u8,
    pub(crate) records: std::ops::Range<u32>,
    // The sides of the draw's path fills.
    pub(crate) sides: std::ops::Range<u32>,
    plain: u32,
    // Whether one of the draw's records is an opaque fill with an
    // interior worth laying down ahead of the paint.
    pub(crate) occluders: bool,
    pub(crate) arc_trig: ArcTrig,
    // The kinds of shapes that the draws before it hold, back to the chunk's
    // last cut.
    older_kinds: u8,
}

impl RunDrawCall {
    // The draw of `segment`, after `last`.
    pub(super) fn new(segment: &DrawnSegment, last: Option<&Self>) -> Self {
        Self {
            older_kinds: last.map_or(0, |last| last.older_kinds | last.key.variant.kinds()),
            key: segment.key,
            band_class: segment.band_class,
            records: segment.records.clone(),
            sides: segment.sides.clone(),
            plain: 0,
            occluders: segment.occluders,
            arc_trig: segment.arc_trig,
        }
    }

    // Takes `segment`, whose records come right after the draw's, if one
    // pipeline draws both over the draw's strip.
    #[inline]
    pub(super) fn absorb(&mut self, segment: &DrawnSegment) -> Option<Paints> {
        if self.records.end != segment.records.start || !self.draws_strip_of(segment) {
            return None;
        }
        let paints = if self.key == segment.key {
            self.paint_occluders(segment)
        } else if self.join_key(segment) {
            self.occluders |= segment.occluders;
            Paints::Anew
        } else {
            return None;
        };
        self.records.end = segment.records.end;
        self.sides.end = segment.sides.end;
        Some(paints)
    }

    #[inline]
    fn paint_occluders(&mut self, segment: &DrawnSegment) -> Paints {
        if self.occluders || !segment.occluders {
            return Paints::AsBefore;
        }
        self.occluders = true;
        Paints::Anew
    }

    // Whether a single non-occluding solid fill record appended right after
    // this draw can extend it directly without joining older draws or
    // demanding a new pipeline.
    #[inline]
    pub(super) fn can_absorb_small_solid(&self, key: ShapePipelineKey, records_start: u32) -> bool {
        self.records.end == records_start
            && self.key == key
            && self.arc_trig == ArcTrig::Written
            && (self.band_class == 0 || self.band_class == record_frame::FRAME_CLASS)
            && self.older_kinds & key.variant.kinds() == 0
    }

    // Whether `segment` may join the draw out of order: it draws with the
    // same pipeline over the same strip, or over a quad the strip holds.
    #[inline]
    pub(super) fn takes(&self, segment: &DrawnSegment) -> bool {
        self.key == segment.key && self.draws_strip_of(segment)
    }

    #[inline]
    fn draws_strip_of(&self, segment: &DrawnSegment) -> bool {
        record_frame::joins(self.band_class, segment.band_class)
            && self.arc_trig == segment.arc_trig
    }

    // Whether `segment` may join a draw out of order when this one is the last:
    // one before it, which holds its kinds, or this one, once its records
    // moved to one before it.
    #[inline]
    pub(super) fn follows_kind_of(&self, segment: &DrawnSegment) -> bool {
        self.older_kinds & segment.key.variant.kinds() != 0
            || self.records.end != segment.records.start
    }

    // Takes `segment`, whose records come after others than the draw's. Until
    // the chunk's next cut the ends of `records` and of `sides` count them
    // alone (see `RecordOrder`).
    pub(super) fn take(&mut self, segment: &DrawnSegment) -> Paints {
        self.records.end += segment.records.end - segment.records.start;
        self.sides.end += segment.sides.end - segment.sides.start;
        self.paint_occluders(segment)
    }

    // Moves the draw to a pipeline that draws `segment`, of another key, too,
    // if few enough records then take a pipeline above their own.
    #[cold]
    #[inline(never)]
    fn join_key(&mut self, segment: &DrawnSegment) -> bool {
        let joined = self.key.joined();
        if segment.key.joined() != joined {
            return false;
        }
        let plain = if self.key == joined {
            self.plain + instance_count(&segment.records, &segment.sides)
        } else {
            instance_count(&self.records, &self.sides)
        };
        if plain > JOINED_PLAIN_RECORDS {
            return false;
        }
        self.key = joined;
        self.plain = plain;
        true
    }

    pub(crate) fn pipelines(&self) -> DemandedPaint {
        DemandedPaint {
            key: self.key,
            occluders: self.occluders,
        }
    }

    // How the paths of the draw lie in its tables, if it draws paths.
    pub(crate) fn path_layout(&self) -> PathLayout {
        if self.sides.is_empty() {
            PathLayout::Records
        } else {
            PathLayout::Sides
        }
    }

    // The indices each record of the draw is instanced over.
    pub(crate) fn indices(&self) -> std::ops::Range<u32> {
        0..strip_indices(band_class_segments(self.band_class))
    }
}

// The sides of the paths at `records` of a stored `run`, if its draw with `key`
// holds paths.
pub(super) fn stored_sides(
    run: &RunDraw,
    key: ShapePipelineKey,
    records: &std::ops::Range<u32>,
) -> std::ops::Range<u32> {
    if !key.variant.draws_paths() {
        return 0..0;
    }
    let shapes = &run.tables().shapes;
    let sides = shapes.sides_of(records.start as usize..records.end as usize);
    table_index(sides.start)..table_index(sides.end)
}

// Cuts the draws from `start` on to `window` of their records, counted across
// them in order, and drops the draws left with none. The window leaves out
// fills of the page alone, so a draw of paths stays whole.
pub(crate) fn window_draws(
    draws: &mut Vec<RunDrawCall>,
    start: usize,
    window: &std::ops::Range<u32>,
) {
    let mut relative = 0u32;
    let mut kept = start;
    for index in start..draws.len() {
        let draw = &mut draws[index];
        let count = draw.records.end - draw.records.start;
        let first = relative;
        relative += count;
        let keep_start = window.start.max(first).min(first + count);
        let keep_end = window.end.min(first + count).max(keep_start);
        draw.records =
            draw.records.start + (keep_start - first)..draw.records.start + (keep_end - first);
        if draw.records.start < draw.records.end {
            draws.swap(kept, index);
            kept += 1;
        }
    }
    draws.truncate(kept);
}
