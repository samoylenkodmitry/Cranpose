//! Draws the shadows of a raster scene.

use cranpose_render_common::{
    graph_scene::RenderDiagnostics,
    layer_shadow::{FlatRun, pixel_centre},
};
use cranpose_ui_graphics::{Brush, BrushSampler, Point, Rect};

use super::{
    Target, clip_rect_to_bounds, shape_rows::ShapePaint, snap_delta_for_anchor,
    snapped_anchor_origin,
};
use crate::{
    pixel::{BlendTable, Pixel},
    shadow::{ShadowDraw, ShadowShape},
};

// The most pixels beside a row's flat run whose coverage one band of a shadow
// keeps.
const SHADOW_COLUMNS: usize = 128;

// A solid paint at the coverage of the flat run drawn last. From the second
// run of one coverage on, a table keeps what it left over each byte.
struct FlatPaint<P: Pixel> {
    coverage: u32,
    paint: P::Paint,
    table: Option<BlendTable>,
}

/// `draw`'s shape and clip where its snap puts them.
pub(super) fn placed_shadow(draw: &ShadowDraw) -> (ShadowShape, Option<Rect>) {
    let snap = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
    (
        draw.shape.translated(snap.x, snap.y),
        draw.clip.map(|clip| clip.translate(snap.x, snap.y)),
    )
}

/// Draws one shadow: its brush at the shadow's coverage of each pixel's
/// centre. Out of line, as are images and the shapes a fill does not paint:
/// the item loop keeps the solid fills and text that most frames draw, and
/// the rest takes code only where it draws.
#[inline(never)]
pub(super) fn draw_shadow<P: Pixel>(
    target: &mut Target<'_, P>,
    draw: &ShadowDraw,
    diagnostics: &RenderDiagnostics,
) {
    if matches!(&draw.brush, Brush::Solid(color) if color.a() <= 0.0) {
        return;
    }
    let (shape, clip) = placed_shadow(draw);
    let Some(bounds) = clip_rect_to_bounds(shape.bounds(), clip, target) else {
        return;
    };
    let snap = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
    let paint = ShapePaint::<P>::new(
        BrushSampler::new(&draw.brush, draw.brush_area.translate(snap.x, snap.y)),
        draw.snap_anchor.map_or_default(snapped_anchor_origin),
        draw.blend_mode,
        diagnostics,
    );
    // Rows alike in what their y gives the coverage take the same coverage
    // at every x: a band of columns computes it for the first of them only.
    let rows = shape.rows();
    let width = bounds.max_x.abs_diff(bounds.min_x) as usize;
    let band = match rows.most_beside() {
        Some(beside) if beside <= SHADOW_COLUMNS => width,
        _ => SHADOW_COLUMNS,
    };
    let mut covered = [0.0_f32; SHADOW_COLUMNS];
    let mut flat_paint: Option<FlatPaint<P>> = None;
    for start in (bounds.min_x..bounds.max_x).step_by(band) {
        let end = bounds.max_x.min(start + band as i32);
        let len = end.abs_diff(start) as usize;
        let mut computed = None;
        let mut flat = FlatRun::EMPTY;
        for py in bounds.min_y..bounds.max_y {
            let center_y = py as f32 + 0.5;
            let key = rows.key(center_y);
            if computed != Some(key) {
                flat = rows.row(start, len, center_y, &mut covered);
                computed = Some(key);
            }
            let pixels = target.row(py, start, end);
            let centre = |place: usize| Point::new(pixel_centre(start, place), center_y);
            let mut beside = covered.iter();
            for side in flat.beside(len) {
                let cells = pixels[side.clone()].iter_mut().zip(side);
                for ((dst, place), &coverage) in cells.zip(&mut beside) {
                    if coverage > 0.0 {
                        paint.blend(dst, centre(place), coverage, diagnostics);
                    }
                }
            }
            if flat.coverage <= 0.0 {
                continue;
            }
            let run = &mut pixels[flat.places.clone()];
            let coverage = flat.coverage.to_bits();
            match &mut flat_paint {
                Some(last) if last.coverage == coverage => {
                    let table = last.table.get_or_insert_with(BlendTable::default);
                    P::blend_run(run, last.paint, Some(table));
                }
                last => match paint.covering(flat.coverage) {
                    Some(paint) => {
                        P::blend_run(run, paint, None);
                        *last = Some(FlatPaint {
                            coverage,
                            paint,
                            table: None,
                        });
                    }
                    None => {
                        for (dst, place) in run.iter_mut().zip(flat.places.clone()) {
                            paint.blend(dst, centre(place), flat.coverage, diagnostics);
                        }
                    }
                },
            }
        }
    }
}
