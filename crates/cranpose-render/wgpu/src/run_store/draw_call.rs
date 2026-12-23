use cranpose_ui_graphics::{RecordSegment, band_class_segments, strip_indices};

use super::{ArcTrigFill, RunBufferMode, active_fill, occlusion_cut, segment_holds_arcs};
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
}

impl RunDrawCall {
    pub(super) fn new(segment: &DrawnSegment) -> Self {
        Self {
            key: segment.key,
            band_class: segment.band_class,
            records: segment.records.clone(),
            plain: 0,
            occluders: segment.occluders,
            arc_trig: segment.arc_trig,
        }
    }

    #[inline]
    pub(super) fn absorb(&mut self, segment: &DrawnSegment) -> bool {
        if segment.key == self.key
            && self.band_class == segment.band_class
            && self.records.end == segment.records.start
            && self.arc_trig == segment.arc_trig
        {
            self.records.end = segment.records.end;
            self.occluders |= segment.occluders;
            return true;
        }
        self.absorb_joined(segment)
    }

    #[cold]
    #[inline(never)]
    fn absorb_joined(&mut self, segment: &DrawnSegment) -> bool {
        if !occlusion_cut::joins(self.band_class, segment.band_class)
            || self.records.end != segment.records.start
            || self.arc_trig != segment.arc_trig
        {
            return false;
        }
        let joined = self.key.joined();
        let plain = if segment.key == self.key {
            self.plain
        } else if segment.key.joined() != joined {
            return false;
        } else if self.key == joined {
            self.plain + (segment.records.end - segment.records.start)
        } else {
            self.records.end - self.records.start
        };
        if plain > JOINED_PLAIN_RECORDS {
            return false;
        }
        if segment.key != self.key {
            self.key = joined;
        }
        self.plain = plain;
        self.records.end = segment.records.end;
        self.occluders |= segment.occluders;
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
