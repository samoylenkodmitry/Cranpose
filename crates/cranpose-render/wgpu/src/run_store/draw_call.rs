use cranpose_ui_graphics::{RecordSegment, band_class_segments, strip_indices};

use super::{ArcTrigFill, RunBufferMode, active_fill, record_frame, segment_holds_arcs};
use crate::{render::ShapePipelineKey, shape_pipelines::DemandedPaint};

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

#[derive(Clone, Debug)]
pub(super) struct DrawnSegment {
    pub(super) key: ShapePipelineKey,
    pub(super) band_class: u8,
    pub(super) records: std::ops::Range<u32>,
    pub(super) occluders: bool,
    pub(super) kinds: u8,
    pub(super) arc_trig: ArcTrig,
}

impl DrawnSegment {
    pub(super) fn of(
        key: ShapePipelineKey,
        band_class: u8,
        records: std::ops::Range<u32>,
        segment: &RecordSegment,
        arc_trig: ArcTrig,
    ) -> Self {
        Self {
            key,
            band_class,
            records,
            occluders: segment.occluders,
            kinds: segment.kinds,
            arc_trig,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunDrawCall {
    pub(crate) key: ShapePipelineKey,
    pub(crate) band_class: u8,
    pub(crate) records: std::ops::Range<u32>,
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
            plain: 0,
            occluders: segment.occluders,
            arc_trig: segment.arc_trig,
        }
    }

    // Takes `segment`, whose records come right after the draw's, if one
    // pipeline draws both over the draw's strip.
    #[inline]
    pub(super) fn absorb(&mut self, segment: &DrawnSegment) -> bool {
        let taken = self.records.end == segment.records.start
            && self.draws_strip_of(segment)
            && (self.key == segment.key || self.join_key(segment));
        if taken {
            self.records.end = segment.records.end;
            self.occluders |= segment.occluders;
        }
        taken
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
    // the chunk's next cut the end of `records` counts them alone (see
    // `RecordOrder`).
    pub(super) fn take(&mut self, segment: &DrawnSegment) {
        self.records.end += segment.records.end - segment.records.start;
        self.occluders |= segment.occluders;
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
            self.plain + (segment.records.end - segment.records.start)
        } else {
            self.records.end - self.records.start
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

    // The indices each record of the draw is instanced over.
    pub(crate) fn indices(&self) -> std::ops::Range<u32> {
        0..strip_indices(band_class_segments(self.band_class))
    }
}
