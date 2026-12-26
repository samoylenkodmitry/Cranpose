//! The shapes of a range of a recorder's segments: how many there are,
//! where they draw and the primitives they came from, for a reader of one
//! run of a recorder that many runs share.

use std::{ops::Range, slice};

use super::{
    BrushShading, FRAGMENT_KIND_FILL, NO_SEGMENT_KEY, OCCLUDER_MIN_AREA, RECORD_KIND_RECT,
    RECORD_KIND_ROUND_RECT, RecordLane, RecordSegment, RecordTables, ShapeRecorder,
    band_interior_area, fill_interior_area,
    materialize::{segment_shapes, visit_shapes},
    pack_flags, record_coverage, rect_row,
};
use crate::{
    BlendMode, Color, CornerRadii, DrawPrimitive, Rect, ShapeRecordBody, ShapeRecordCurve,
    StrokeCap,
};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ShapeRecorder {
    /// Builds the GPU shape record body, curve and single-record segment for a solid
    /// `SrcOver` rect or rounded-rect background (`color.a() > 0.0`).
    pub fn solid_background_record(
        rect: Rect,
        radii: Option<CornerRadii>,
        color: Color,
    ) -> (ShapeRecordBody, ShapeRecordCurve, RecordSegment) {
        let Color(r, g, b, a) = color;
        let (kind, radii_arr) = match radii {
            Some(radii) => (
                RECORD_KIND_ROUND_RECT,
                [
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                ],
            ),
            None => (RECORD_KIND_RECT, [0.0; 4]),
        };
        let flags = pack_flags(kind, None, BlendMode::SrcOver, StrokeCap::Butt)
            | BrushShading::Solid.flag();
        let body = ShapeRecordBody {
            rect: rect_row(rect),
            color: [r, g, b, a],
            stroke_width: 0.0,
            flags,
            brush: 0,
            placement: 0,
            arc_geometry: [0.0; 4],
        };
        let curve = ShapeRecordCurve {
            radii: radii_arr,
            arc_normalized: [0.0; 4],
        };
        let translucent = a < 1.0;
        let area = rect.width * rect.height;
        let (interiors, occluders) = match radii {
            None => (false, !translucent && area >= OCCLUDER_MIN_AREA),
            Some(_) => {
                let rounded = radii_arr[0]
                    .max(radii_arr[1])
                    .max(radii_arr[2].max(radii_arr[3]))
                    > 0.0;
                let interiors = rounded
                    && area > 0.0
                    && band_interior_area(rect.width, rect.height, radii_arr) * 2.0 >= area;
                let occluders = !translucent
                    && area >= OCCLUDER_MIN_AREA
                    && fill_interior_area(rect.width, rect.height, radii_arr) >= OCCLUDER_MIN_AREA;
                (interiors, occluders)
            }
        };
        let bare_interiors = interiors && translucent;
        let segment = RecordSegment {
            lane: RecordLane::Shapes,
            start: 0,
            count: 1,
            blend: BlendMode::SrcOver,
            gradient: false,
            vertex_gradient: false,
            brushes: 1,
            kinds: 1u8 << FRAGMENT_KIND_FILL,
            band_class: 0,
            interiors,
            occluders,
            bare_interiors,
        };
        (body, curve, segment)
    }

    /// Whether a solid `SrcOver` rect or rounded-rect background qualifies as a
    /// depth-prepass occluder.
    pub fn solid_background_occludes(
        width: f32,
        height: f32,
        radii: Option<CornerRadii>,
        color: Color,
    ) -> bool {
        if color.3 < 1.0 {
            return false;
        }
        let area = width * height;
        if area < OCCLUDER_MIN_AREA {
            return false;
        }
        match radii {
            None => true,
            Some(radii) => {
                let radii_arr = [
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                ];
                fill_interior_area(width, height, radii_arr) >= OCCLUDER_MIN_AREA
            }
        }
    }

    /// An empty recorder with room for `shapes` shapes in `segments`
    /// segments, so that shapes that fit grow none of its tables.
    pub fn with_capacity(shapes: usize, segments: usize) -> Self {
        Self::with_tables(RecordTables::with_capacity(shapes, segments))
    }

    // An empty recorder over `tables`.
    pub(super) fn with_tables(tables: RecordTables) -> Self {
        Self {
            tables,
            gradient_lists: crate::rare_list::RareList::default(),
            last_segment_key: NO_SEGMENT_KEY,
            segment_waste: 0,
            min: [f32::INFINITY; 2],
            max: [f32::NEG_INFINITY; 2],
        }
    }

    /// Bytes the recorder holds on the heap, which a cleared recorder keeps
    /// for its next shapes: the room of its tables and of its gradients'
    /// lists.
    pub fn heap_bytes(&self) -> usize {
        self.tables.heap_bytes() + self.gradient_lists.heap_bytes()
    }

    /// Starts a segment of its own for the next shape, so that a run can
    /// name the shapes recorded after this call apart from those before.
    pub fn end_segment(&mut self) {
        self.last_segment_key = NO_SEGMENT_KEY;
        self.segment_waste = 0;
    }

    /// Records one solid `SrcOver` rect or round-rect background in a segment
    /// of its own and returns its segment range and coverage, or `None` when
    /// transparent. Matches [`Self::push_rect`] / [`Self::push_round_rect`]
    /// followed by [`Self::end_segment`].
    #[inline]
    pub fn push_solid_background_span(
        &mut self,
        rect: Rect,
        radii: Option<CornerRadii>,
        color: Color,
    ) -> Option<(Range<u32>, Rect)> {
        let Color(_, _, _, a) = color;
        if a <= 0.0 {
            self.include_bounds(rect);
            self.end_segment();
            return None;
        }
        let (body, curve, mut segment) = Self::solid_background_record(rect, radii, color);
        self.include_bounds(rect);
        let tables = self.tables_mut();
        let index = u32::try_from(tables.shapes.len()).expect("shape count fits in u32");
        tables.shapes.push_row_with(|| body, || curve);
        let seg_start = u32::try_from(tables.segments.len()).expect("segment count fits in u32");
        segment.start = index;
        tables.segments.push(segment);
        self.end_segment();
        Some((seg_start..seg_start + 1, rect))
    }

    /// How many shapes the recorder holds before its storage grows.
    pub fn shape_capacity(&self) -> usize {
        self.tables.shapes.capacity()
    }

    /// Drops the segments from `len` on with their shapes, the shapes
    /// recorded last. The gradient tables stay whole while a shape left
    /// paints with a brush.
    pub fn truncate_segments(&mut self, len: u32) {
        self.tables.truncate_segments(len);
        self.forget_unused_gradient_lists();
    }

    /// Gives back the room growth left in the recorder's tables. The shapes
    /// stay.
    pub fn trim_growth(&mut self) {
        self.tables.trim_growth();
    }

    /// Keeps the segments `keep` takes, by index, with their shapes, moved
    /// to the front in order, and drops every other segment and shape. The
    /// gradient tables stay whole while a kept shape paints with a brush.
    pub fn keep_segments(&mut self, keep: impl Fn(u32) -> bool) {
        self.tables.keep_segments(keep);
        self.forget_unused_gradient_lists();
    }

    // Lets go of the gradient lists once the tables dropped their brushes,
    // and starts a segment of its own for the next shape. The bounds stay:
    // they still hold every shape left.
    fn forget_unused_gradient_lists(&mut self) {
        if self.tables.brushes().is_empty() {
            self.gradient_lists.clear();
        }
        self.end_segment();
    }

    /// Iterates over the segments in the index range `segments`.
    pub fn segments_in(&self, segments: &Range<u32>) -> slice::Iter<'_, RecordSegment> {
        self.tables.segments[segments.start as usize..segments.end as usize].iter()
    }

    /// How many shapes the segments `segments` hold.
    pub fn shape_count_in(&self, segments: &Range<u32>) -> u32 {
        self.segments_in(segments)
            .filter(|segment| segment.lane == RecordLane::Shapes)
            .map(|segment| segment.count)
            .sum()
    }

    /// The rect the pixels of the shapes from the shape at index `first` on
    /// lie within; `None` when the recorder holds no shape past `first`.
    pub fn coverage_from(&self, first: usize) -> Option<Rect> {
        self.tables.shapes.bodies()[first..]
            .iter()
            .map(record_coverage)
            .reduce(|covered, coverage| covered.union(coverage))
    }

    /// Records the shapes in `segments` of `source` again after this
    /// recorder's shapes, from the primitives they were recorded from.
    pub fn push_shapes_of(&mut self, source: &Self, segments: &Range<u32>) {
        for segment in source.segments_in(segments) {
            if segment.lane != RecordLane::Shapes {
                continue;
            }
            for index in segment.range() {
                self.push_shape_of(source, index);
            }
        }
    }

    /// The primitives each shape in `segments` was recorded from, in order.
    pub fn shape_primitives_in<'a>(
        &'a self,
        segments: &Range<u32>,
    ) -> impl Iterator<Item = DrawPrimitive> + use<'a> {
        self.segments_in(segments)
            .filter(|segment| segment.lane == RecordLane::Shapes)
            .flat_map(|segment| segment_shapes(self, segment))
    }

    /// Runs `visit` on what [`Self::shape_primitives_in`] yields, without the
    /// iterator's step between segments.
    pub fn for_each_shape_in(&self, segments: &Range<u32>, mut visit: impl FnMut(DrawPrimitive)) {
        for segment in self.segments_in(segments) {
            if segment.lane == RecordLane::Shapes {
                visit_shapes(self, segment, &mut visit);
            }
        }
    }
}
