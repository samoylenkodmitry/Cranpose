//! How a recording hands out the primitives and brushes its tables hold.

use std::{ops::Range, slice};

use super::{
    BRUSH_KIND_RADIAL, BRUSH_KIND_SWEEP, BlendMode, Brush, Color, CornerRadii, DrawPrimitive,
    GradientLists, GroupMarker, Point, RECORD_KIND_ARC, RECORD_KIND_LINE, RECORD_KIND_ROUND_RECT,
    RecordLane, RecordSegment, RecordingContent, ShapeRecord, ShapeRecorder, TILE_MODES, row_rect,
};
use crate::Trapezoid;

// Every primitive of a recording's parts in recorded order, content
// markers included.
pub(super) fn parts_primitives_with_markers<'a>(
    shapes: &'a ShapeRecorder,
    content: &'a RecordingContent,
) -> impl Iterator<Item = DrawPrimitive> + use<'a> {
    let segments = shapes.tables.segments.iter();
    parts_primitives(shapes, content, segments, ContentMarkers::Included)
}

// The primitives of `segments` of a recording's parts in recorded order.
pub(super) fn parts_primitives<'a>(
    shapes: &'a ShapeRecorder,
    content: &'a RecordingContent,
    segments: slice::Iter<'a, RecordSegment>,
    markers: ContentMarkers,
) -> impl Iterator<Item = DrawPrimitive> + use<'a> {
    segments.flat_map(move |segment| parts_segment_primitives(shapes, content, segment, markers))
}

// Whether a walk of a recording's segments hands out its content markers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ContentMarkers {
    Included,
    Skipped,
}

// The primitives of `segment` of a recording's parts.
fn parts_segment_primitives<'a>(
    shapes: &'a ShapeRecorder,
    content: &'a RecordingContent,
    segment: &RecordSegment,
    markers: ContentMarkers,
) -> impl Iterator<Item = DrawPrimitive> + use<'a> {
    let lane = segment.lane;
    let sides = sides_of_paths(shapes, segment);
    let holds_paths = sides.is_some();
    sides
        .unwrap_or_else(|| segment.range())
        .filter_map(move |place| match lane {
            RecordLane::Shapes if holds_paths => materialize_slice(shapes, place),
            RecordLane::Shapes => Some(materialize_shape(shapes, place, None)),
            RecordLane::Others => Some(content.others[place].clone()),
            RecordLane::Content => {
                (markers == ContentMarkers::Included).then_some(DrawPrimitive::Content)
            }
            RecordLane::GroupStart => Some(DrawPrimitive::Group(GroupMarker::Start(
                content.groups.list()[place],
            ))),
            RecordLane::GroupEnd => Some(DrawPrimitive::Group(GroupMarker::End)),
        })
}

// The primitives of `segment`, which holds shapes: one for each record, or one
// for each slice of its paths.
pub(super) fn segment_shapes<'a>(
    shapes: &'a ShapeRecorder,
    segment: &RecordSegment,
) -> impl Iterator<Item = DrawPrimitive> + use<'a> {
    let (sides, records) = sides_of_paths(shapes, segment)
        .map_or_else(|| (0..0, segment.range()), |sides| (sides, 0..0));
    sides
        .filter_map(|side| materialize_slice(shapes, side))
        .chain(records.map(|index| materialize_shape(shapes, index, None)))
}

// Runs `visit` on what [`segment_shapes`] yields. The slices of paths take a way
// of their own, so the loop over records holds one call alone.
#[inline]
pub(super) fn visit_shapes(
    shapes: &ShapeRecorder,
    segment: &RecordSegment,
    visit: &mut impl FnMut(DrawPrimitive),
) {
    if segment.holds_paths() {
        visit_slices(shapes, segment, visit);
        return;
    }
    for index in segment.range() {
        visit(materialize_shape(shapes, index, None));
    }
}

#[inline(never)]
fn visit_slices(
    shapes: &ShapeRecorder,
    segment: &RecordSegment,
    visit: &mut dyn FnMut(DrawPrimitive),
) {
    shapes
        .tables
        .shapes
        .sides_of(segment.range())
        .filter_map(|side| materialize_slice(shapes, side))
        .for_each(visit);
}

fn sides_of_paths(shapes: &ShapeRecorder, segment: &RecordSegment) -> Option<Range<usize>> {
    segment
        .holds_paths()
        .then(|| shapes.tables.shapes.sides_of(segment.range()))
}

// The slice of a path from `side` on, unless that side ends its slices.
fn materialize_slice(shapes: &ShapeRecorder, side: usize) -> Option<DrawPrimitive> {
    let sides = shapes.tables.shapes.sides();
    let near = sides[side];
    let slice = near.slice_to(*sides.get(side + 1)?)?;
    let path = near.path() as usize;
    Some(materialize_shape(shapes, path, Some(&slice)))
}

// The exact [`DrawPrimitive`] from which record `index` of `shapes` was made,
// or `slice` of the path that the record holds. Both are made here, so that
// [`brush_of`] has one use and is inlined.
pub(super) fn materialize_shape(
    shapes: &ShapeRecorder,
    index: usize,
    slice: Option<&Trapezoid>,
) -> DrawPrimitive {
    let record = shapes
        .tables
        .shapes
        .get(index)
        .expect("recorded shape index");
    let rect = record.rect_value();
    let brush = brush_of(shapes, &record);
    let stroke = record.stroke();
    let primitive = match (record.kind(), slice) {
        (_, Some(&trapezoid)) => DrawPrimitive::Trapezoid {
            rect: row_rect(record.radii),
            brush,
            trapezoid,
        },
        (RECORD_KIND_ROUND_RECT, _) => DrawPrimitive::RoundRect {
            rect,
            brush,
            radii: CornerRadii {
                top_left: record.radii[0],
                top_right: record.radii[1],
                bottom_right: record.radii[2],
                bottom_left: record.radii[3],
            },
            stroke,
        },
        (RECORD_KIND_LINE, _) => DrawPrimitive::Line {
            rect,
            brush,
            start: Point::new(record.arc[0], record.arc[1]),
            end: Point::new(record.arc_band[2], record.arc_band[3]),
            stroke: stroke.unwrap_or_default(),
        },
        (RECORD_KIND_ARC, _) => DrawPrimitive::Arc {
            rect,
            brush,
            center: Point::new(record.arc[0], record.arc[1]),
            radius: record.arc[2],
            start_angle: record.arc_band[0],
            sweep_angle: record.arc_band[1],
            stroke,
            inner_radius: record.arc[3],
        },
        _ => DrawPrimitive::Rect {
            rect,
            brush,
            stroke,
        },
    };
    let blend_mode = record.blend_mode();
    if blend_mode == BlendMode::SrcOver {
        primitive
    } else {
        DrawPrimitive::Blend {
            primitive: Box::new(primitive),
            blend_mode,
        }
    }
}

// The brush of a record of `shapes`: its solid colour, or the gradient
// rebuilt from the tables exactly as the app gave it.
pub(super) fn brush_of(shapes: &ShapeRecorder, record: &ShapeRecord) -> Brush {
    if record.brush == 0 {
        return Brush::Solid(Color(
            record.color[0],
            record.color[1],
            record.color[2],
            record.color[3],
        ));
    }
    let index = record.brush as usize - 1;
    let brush = &shapes.tables.brushes()[index];
    let GradientLists { colors, stops } = shapes.gradient_lists[index].clone();
    let [a, b, c, d] = brush.params;
    let tile_mode = TILE_MODES[brush.tile_mode as usize];
    match brush.kind {
        BRUSH_KIND_RADIAL => Brush::RadialGradient {
            colors,
            stops,
            center: Point::new(a, b),
            radius: c,
            tile_mode,
        },
        BRUSH_KIND_SWEEP => Brush::SweepGradient {
            colors,
            stops,
            center: Point::new(a, b),
        },
        _ => Brush::LinearGradient {
            colors,
            stops,
            start: Point::new(a, b),
            end: Point::new(c, d),
            tile_mode,
        },
    }
}
