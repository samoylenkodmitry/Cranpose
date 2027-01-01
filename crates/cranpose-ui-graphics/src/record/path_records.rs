//! The records of path fills: one for each fill, and a side for each upright
//! line between which its slices lie.

use bytemuck::Zeroable;

use super::{
    BrushShading, CAP_SHIFT, PATH_BIT, RECORD_KIND_LINE, RecordLane, ShapeRecorder, TRAPEZOID_CAP,
    blend_of, materialize::materialize_shape, pack_flags, paints_nothing, segment_key,
};
use crate::{
    BlendMode, ScopeBrush, ShapeRecordBody, ShapeRecordCurve, SliceSide, StrokeCap,
    float::same_bits,
};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ShapeRecorder {
    // Has `lay` append the sides of a path's slices to the table of sides, as
    // [`crate::ShapeRecords::lay_sides`] does.
    #[inline]
    pub(crate) fn lay_sides(
        &mut self,
        lay: impl FnOnce(&mut Vec<SliceSide>) -> Option<()>,
    ) -> Option<usize> {
        self.tables_mut().shapes.lay_sides(lay)
    }

    // Records a path fill as one record that names the sides of its slices,
    // which lie in the table from `from` on. A fill that comes right after
    // another with the same paint joins its record. A path without a slice
    // leaves no record, so two sides at least lie there.
    pub(crate) fn push_path(&mut self, from: usize, brush: ScopeBrush<'_>, blend: BlendMode) {
        let paint = self.intern_path_brush(brush);
        self.push_painted_path(from, paint, blend);
    }

    fn push_painted_path(
        &mut self,
        from: usize,
        (brush, color): (u32, [f32; 4]),
        blend: BlendMode,
    ) {
        let flags = pack_flags(RECORD_KIND_LINE, None, blend, StrokeCap::Butt)
            | (TRAPEZOID_CAP << CAP_SHIFT)
            | PATH_BIT;
        let body = ShapeRecordBody {
            rect: [0.0; 4],
            color,
            stroke_width: 0.0,
            flags,
            brush,
            placement: 0,
            arc_geometry: [0.0; 4],
        };
        let curve = ShapeRecordCurve::zeroed();
        let shading = self.brush_shading(&body);
        if !self.goes_on_path(&body, (blend, shading)) {
            if paints_nothing(&body, blend) {
                let bounds = self.tables_mut().shapes.drop_sides(from);
                self.include_bounds(bounds);
                return;
            }
            self.push_shaded(body, curve, [0.0; 4], (blend, shading), None);
        }
        let bounds = self.tables_mut().shapes.extend_path(from);
        self.include_bounds(bounds);
    }

    // Records the shape at `index` of `source` again, a path with all of its
    // slices in one record.
    pub(super) fn push_shape_of(&mut self, source: &Self, index: usize) {
        let shapes = &source.tables.shapes;
        let body = &shapes.bodies()[index];
        if !body.is_path() {
            self.push_primitive(materialize_shape(source, index, None));
            return;
        }
        let brush = self.intern_brush_of(source, body.brush);
        let sides = &shapes.sides()[body.path_sides()];
        let from = self.tables_mut().shapes.push_sides(sides);
        self.push_painted_path(from, (brush, body.color), blend_of(body.flags));
    }

    // Whether the path of `body` goes on from the one recorded last, in its
    // record and its segment.
    fn goes_on_path(
        &self,
        body: &ShapeRecordBody,
        (blend, shading): (BlendMode, BrushShading),
    ) -> bool {
        let key = segment_key(RecordLane::Shapes, blend, shading, true);
        self.last_segment_key == key
            && self.tables.shapes.bodies().last().is_some_and(|last| {
                last.flags == body.flags | shading.flag()
                    && last.brush == body.brush
                    && same_bits(last.color, body.color)
            })
    }
}
