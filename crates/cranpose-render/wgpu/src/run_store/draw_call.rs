use cranpose_ui_graphics::{RecordSegment, band_class_segments, strip_indices};

use super::occlusion_cut;
use crate::{render::ShapePipelineKey, shape_pipelines::DemandedPaint};

pub(super) const JOINED_PLAIN_RECORDS: u32 = 16;

#[derive(Clone, Debug)]
pub(super) struct DrawnSegment {
    pub(super) key: ShapePipelineKey,
    pub(super) band_class: u8,
    pub(super) records: std::ops::Range<u32>,
    pub(super) occluders: bool,
    pub(super) kinds: u8,
}

impl DrawnSegment {
    pub(super) fn of(
        key: ShapePipelineKey,
        band_class: u8,
        records: std::ops::Range<u32>,
        segment: &RecordSegment,
    ) -> Self {
        Self {
            key,
            band_class,
            records,
            occluders: segment.occluders,
            kinds: segment.kinds,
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
}

impl RunDrawCall {
    pub(super) fn new(segment: &DrawnSegment) -> Self {
        Self {
            key: segment.key,
            band_class: segment.band_class,
            records: segment.records.clone(),
            plain: 0,
            occluders: segment.occluders,
        }
    }

    #[inline]
    pub(super) fn absorb(&mut self, segment: &DrawnSegment) -> bool {
        if segment.key == self.key
            && self.band_class == segment.band_class
            && self.records.end == segment.records.start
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
