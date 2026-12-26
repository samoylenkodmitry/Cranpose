// How a draw scope records a path: a fill as the slices the GPU draws, a
// stroke as lines, or as the fill of its outline where its lines' overlaps
// would show, and the cached coverage mask a path that cannot be sliced
// falls back to.

use crate::{
    BlendMode, Brush, CommandRecorder, DashPathEffect, DrawPrimitive, ImageSampling, PathContour,
    PathFillRule, Point, Rect, Size, SliceSide, Stroke, StrokeCap, StrokeJoin, TileMode,
    VectorPath,
    path::{DrawStyle, Path},
    path_fill::PathSlicer,
    polyline_slices::slice_polyline,
    stroke::LineGeometry,
    stroke_outline::ContourClosure,
    vector_path_mask::{
        PathSide, VECTOR_PATH_SUPERSAMPLE, rasterize_vector_path, vector_path_mask_cache_get,
        vector_path_mask_cache_put, vector_path_mask_key,
    },
};

pub(crate) fn record_path(
    recording: &mut CommandRecorder<'_>,
    size: Size,
    path: &Path,
    brush: &Brush,
    style: DrawStyle,
    blend_mode: BlendMode,
) {
    let (stroke, dash) = match style {
        DrawStyle::Fill => {
            record_path_fill(recording, size, path.contours(), brush, blend_mode);
            return;
        }
        DrawStyle::Stroke(stroke) => (stroke, None),
        DrawStyle::DashedStroke(stroke, dash) => (stroke, Some(dash)),
    };
    if !stroke.is_visible() {
        return;
    }
    // Keep one stroke geometry for every opacity: a single open segment has no
    // joins, and an opaque round-capped round-joined stroke draws the same
    // capsule union as `StrokeOutline` without duplicate corner dots. Every
    // other multi-segment stroke builds the joined outline so opacity changes
    // only colour, never corner shape.
    let uses_line_run = is_one_segment(path)
        || (!overlaps_show(brush, blend_mode)
            && stroke.join == StrokeJoin::Round
            && stroke.cap == StrokeCap::Round);
    if !uses_line_run {
        record_stroke_outline(recording, size, path, (stroke, dash), brush, blend_mode);
        return;
    }
    let mut run = recording.line_run(brush, stroke, blend_mode);
    for_each_line(path, stroke, dash, |line| {
        run.push(line.start, line.end, line.cap);
    });
}

// Whether the lines of a stroke show where they overlap: a brush that is not
// opaque paints an overlap twice as deep, and a blend other than plain
// source-over reads what the line beneath drew.
fn overlaps_show(brush: &Brush, blend_mode: BlendMode) -> bool {
    blend_mode != BlendMode::SrcOver
        || match brush {
            Brush::Solid(color) => color.3 < 1.0,
            Brush::LinearGradient {
                tile_mode: TileMode::Decal,
                ..
            }
            | Brush::RadialGradient {
                tile_mode: TileMode::Decal,
                ..
            } => true,
            gradient => gradient.colors().iter().any(|color| color.3 < 1.0),
        }
}

// Whether `path` is one open segment, whose line, or dashes, cannot overlap.
fn is_one_segment(path: &Path) -> bool {
    matches!(path.contours(), [contour] if !contour.closed && contour.points.len() <= 2)
}

// Records a stroke as one fill of what its lines cover, so it paints each
// point once.
fn record_stroke_outline(
    recording: &mut CommandRecorder<'_>,
    size: Size,
    path: &Path,
    (stroke, dash): (Stroke, Option<DashPathEffect>),
    brush: &Brush,
    blend_mode: BlendMode,
) {
    let open = match path.contours() {
        [contour] if dash.is_none() && stroke.cap != StrokeCap::Round && !contour.closed => {
            Some(&contour.points)
        }
        _ => None,
    };
    if let Some(points) = open
        && recording.push_path(Rect::from_size(size), (brush, blend_mode), |sides| {
            slice_polyline(points, stroke, sides)
        })
    {
        return;
    }
    let mut outline = crate::thread_state::with(|state| state.stroke_outline.take());
    outline.clear();
    if let Some(points) = open
        && let Some((pos, neg)) = outline.build_open_sides(points, stroke)
    {
        let sliced = record_slices(recording, size, (brush, blend_mode), |slicer, sides| {
            slicer.slice_sides(pos, neg, sides)
        });
        if !sliced {
            outline.materialize_open_sides();
            record_path_fill(recording, size, outline.contours(), brush, blend_mode);
        }
        crate::thread_state::with(|state| state.stroke_outline.replace(outline));
        return;
    }
    for contour in path.contours() {
        if let Some(dash) = dash {
            for_each_contour_dash(contour, dash, |piece| {
                outline.add_contour(piece, ContourClosure::Open, stroke);
            });
        } else {
            let closure = if contour.closed {
                ContourClosure::Closed
            } else {
                ContourClosure::Open
            };
            outline.add_contour(&contour.points, closure, stroke);
        }
    }
    record_path_fill(recording, size, outline.contours(), brush, blend_mode);
    crate::thread_state::with(|state| state.stroke_outline.replace(outline));
}

// Out of line in a page: most strokes are solid.
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn for_each_contour_dash(
    contour: &PathContour,
    dash: DashPathEffect,
    mut piece: impl FnMut(&[Point]),
) {
    let closing = contour
        .closed
        .then(|| contour.points.first().copied())
        .flatten();
    let points: std::borrow::Cow<'_, [Point]> = match closing {
        Some(first) => {
            std::borrow::Cow::Owned(contour.points.iter().copied().chain([first]).collect())
        }
        None => std::borrow::Cow::Borrowed(&contour.points),
    };
    dash.for_each_dash(&points, &mut piece);
}

// Calls `line` with each line a stroke of `path` draws, dashed by `dash`.
fn for_each_line(
    path: &Path,
    stroke: Stroke,
    dash: Option<DashPathEffect>,
    mut line: impl FnMut(LineGeometry),
) {
    for contour in path.contours() {
        let Some(dash) = dash else {
            crate::for_each_stroke_line(&contour.points, contour.closed, stroke, &mut line);
            continue;
        };
        for_each_contour_dash(contour, dash, |piece| {
            crate::for_each_stroke_line(piece, false, stroke, &mut line);
        });
    }
}

/// Records the fill of `path` as the slices the GPU draws, its brush
/// resolved against the scope's rect; a path that cannot be sliced is
/// rasterized into a mask instead.
// A path's fill and a stroke's outline both come here, so the slicer keeps
// one caller.
fn record_path_fill(
    recording: &mut CommandRecorder<'_>,
    size: Size,
    path: &[PathContour],
    brush: &Brush,
    blend_mode: BlendMode,
) {
    let contours = path.iter().map(|contour| contour.points.as_slice());
    let sliced = record_slices(recording, size, (brush, blend_mode), |slicer, sides| {
        slicer.slice(contours, PathFillRule::NonZero, sides)
    });
    if !sliced {
        record_vector_path(
            recording,
            &crate::path::contours_vector_path(path, PathFillRule::NonZero),
            brush,
            Rect::from_size(size),
            blend_mode,
            PathSide::Inside,
        );
    }
}

// Records the slices that `slice` cuts with the thread's slicer, their brush
// resolved against the scope's rect. False when they do not cover the path.
fn record_slices(
    recording: &mut CommandRecorder<'_>,
    size: Size,
    paint: (&Brush, BlendMode),
    slice: impl FnOnce(&mut PathSlicer, &mut Vec<SliceSide>) -> Option<()>,
) -> bool {
    recording.push_path(Rect::from_size(size), paint, |sides| {
        crate::thread_state::with(|state| slice(&mut state.path_slicer.borrow_mut(), sides))
    })
}

/// Rasterizes the `side` of `path`'s edge into a cached image and
/// records it, blended by `blend_mode`. A gradient `brush` resolves
/// against `brush_rect`.
// Out of line in a page: the slicer takes most paths.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn record_vector_path(
    recording: &mut CommandRecorder<'_>,
    path: &VectorPath,
    brush: &Brush,
    brush_rect: Rect,
    blend_mode: BlendMode,
    side: PathSide,
) {
    if path.is_empty() || !brush.paints() {
        return;
    }
    let bounds = path.bounds();
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }

    // Keep solid opacity on DrawPrimitive::Image rather than baking it into
    // the cached Alpha8 coverage mask so opacity animations reuse the same
    // rasterized mask and GPU texture.
    let opaque_brush;
    let (mask_brush, image_alpha) = match brush {
        Brush::Solid(color) => {
            opaque_brush = Brush::Solid(color.with_alpha(1.0));
            (&opaque_brush, color.3.clamp(0.0, 1.0))
        }
        other => (other, 1.0),
    };

    let rect = vector_mask_rect(bounds);
    for_each_mask_tile(rect, |tile| {
        let origin = Point::new(tile.x, tile.y);
        let mask_size = (
            (tile.width * VECTOR_PATH_SUPERSAMPLE).ceil().max(1.0) as usize,
            (tile.height * VECTOR_PATH_SUPERSAMPLE).ceil().max(1.0) as usize,
        );
        let key = vector_path_mask_key(path, origin, mask_size, mask_brush, brush_rect, side);
        let image = match vector_path_mask_cache_get(key) {
            Some(image) => image,
            None => {
                let Some(image) =
                    rasterize_vector_path(path, mask_brush, brush_rect, origin, mask_size, side)
                else {
                    return;
                };
                vector_path_mask_cache_put(key, image.clone());
                image
            }
        };

        let image = DrawPrimitive::Image {
            rect: tile,
            image,
            alpha: image_alpha,
            color_filter: None,
            sampling: ImageSampling::Linear,
            src_rect: None,
        };
        recording.push_other(if blend_mode == BlendMode::SrcOver {
            image
        } else {
            DrawPrimitive::Blend {
                primitive: Box::new(image),
                blend_mode,
            }
        });
    });
}

// Calls `tile` with each part of `rect` one coverage mask holds: a mask is
// an image of at most `MAX_MASK_PIXELS` a side, so a larger rect takes
// several, side by side.
fn for_each_mask_tile(rect: Rect, mut tile: impl FnMut(Rect)) {
    const MAX_MASK_PIXELS: f32 = 4096.0;
    const SIDE: f32 = MAX_MASK_PIXELS / VECTOR_PATH_SUPERSAMPLE;

    let mut y = 0.0;
    while y < rect.height {
        let height = (rect.height - y).min(SIDE);
        let mut x = 0.0;
        while x < rect.width {
            let width = (rect.width - x).min(SIDE);
            tile(Rect {
                x: rect.x + x,
                y: rect.y + y,
                width,
                height,
            });
            x += SIDE;
        }
        y += SIDE;
    }
}

/// The rect a path's coverage mask covers: its bounds out to whole pixels and
/// one pixel more each way, so the anti-aliased edge fits.
pub(crate) fn vector_mask_rect(bounds: Rect) -> Rect {
    let x = bounds.x.floor() - 1.0;
    let y = bounds.y.floor() - 1.0;
    Rect {
        x,
        y,
        width: (bounds.x + bounds.width).ceil() - x + 1.0,
        height: (bounds.y + bounds.height).ceil() - y + 1.0,
    }
}
