// How a draw scope records a path: a fill as the slices the GPU draws, a
// stroke as lines, or as the fill of its outline where its lines' overlaps
// would show, and the cached coverage mask a path that cannot be sliced
// falls back to.

use crate::{
    BlendMode, Brush, CommandRecorder, DashPathEffect, DrawPrimitive, ImageSampling, PathContour,
    PathFillRule, Point, Rect, Size, SliceSide, Stroke, StrokeCap, StrokeJoin, TileMode,
    VectorPath,
    dash_walk::walk_dashes,
    mask_tiles::MaskTiles,
    path::{DrawStyle, Path},
    path_fill::PathSlicer,
    polyline_slices::slice_polyline,
    stroke::LineGeometry,
    stroke_outline::ContourClosure,
    vector_path_mask::{
        MaskRaster, PathSide, rasterize_vector_path, vector_path_mask_cache_get,
        vector_path_mask_cache_put, vector_path_mask_key,
    },
};

// A stroke's dash pattern, and the rect outside which a line of very many dashes
// needs none.
#[derive(Clone, Copy)]
struct Dashes {
    pattern: DashPathEffect,
    near: Rect,
}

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
        DrawStyle::DashedStroke(stroke, pattern) => {
            let near = recording.near();
            (stroke, Some(Dashes { pattern, near }))
        }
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
    (stroke, dash): (Stroke, Option<Dashes>),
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
    Dashes { pattern, near }: Dashes,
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
    walk_dashes(&pattern, &points, Some(near), &mut piece);
}

// Calls `line` with each line a stroke of `path` draws, dashed by `dash`.
fn for_each_line(
    path: &Path,
    stroke: Stroke,
    dash: Option<Dashes>,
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
        record_path_mask(
            recording,
            &crate::path::contours_vector_path(path, PathFillRule::NonZero),
            (brush, blend_mode),
            size,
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

// Records the fill of `path` as coverage masks. A gradient `brush` resolves
// against the rect of a scope of `size`.
pub(crate) fn record_path_mask(
    recording: &mut CommandRecorder<'_>,
    path: &VectorPath,
    paint: (&Brush, BlendMode),
    size: Size,
) {
    let tiles = MaskTiles::over(path.bounds(), recording);
    record_vector_path(recording, (path, PathSide::Inside), paint, size, &tiles);
}

// Rasterizes the `side` of `path`'s edge into cached images over `tiles` and
// records them, blended by `blend_mode`.
// Out of line in a page: the slicer takes most paths.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(crate) fn record_vector_path(
    recording: &mut CommandRecorder<'_>,
    (path, side): (&VectorPath, PathSide),
    (brush, blend_mode): (&Brush, BlendMode),
    size: Size,
    tiles: &MaskTiles,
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

    let brush_rect = Rect::from_size(size);
    let samples = tiles.samples();
    tiles.for_each(|tile| {
        let origin = Point::new(tile.x, tile.y);
        let pixels = |length: f32, samples: f32| (length * samples).ceil().max(1.0);
        let width = pixels(tile.width, samples.width);
        let height = pixels(tile.height, samples.height);
        let raster = MaskRaster {
            origin,
            size: (width as usize, height as usize),
            samples,
            side,
        };
        let key = vector_path_mask_key(path, mask_brush, brush_rect, raster);
        let image = match vector_path_mask_cache_get(key) {
            Some(image) => image,
            None => {
                let Some(image) = rasterize_vector_path(path, mask_brush, brush_rect, raster)
                else {
                    return;
                };
                vector_path_mask_cache_put(key, image.clone());
                image
            }
        };

        let image = DrawPrimitive::Image {
            rect: Rect::from_origin_size(
                origin,
                Size::new(width / samples.width, height / samples.height),
            ),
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
