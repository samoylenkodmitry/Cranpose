//! Draws the shadows of a raster scene.

use cranpose_render_common::{brush_sampling::color_to_rgba, graph_scene::RenderDiagnostics};
use cranpose_ui_graphics::{Brush, BrushSampler, Point, Rect};

use super::{
    Target, clip_rect_to_bounds, shape_rows::ShapePaint, snap_delta_for_anchor,
    snapped_anchor_origin,
};
use crate::{
    pixel::{BlendTable, Pixel},
    shadow::{ShadowDraw, ShadowShape},
};

// The columns of a shadow whose coverage one band of rows shares.
const SHADOW_COLUMNS: usize = 128;

#[derive(Clone, Copy)]
enum BandCoverage {
    Empty,
    Uniform(f32),
    Varying,
}

impl BandCoverage {
    fn of(covered: &[f32]) -> Self {
        let Some((&first, rest)) = covered.split_first() else {
            return Self::Empty;
        };
        if rest
            .iter()
            .any(|coverage| coverage.to_bits() != first.to_bits())
        {
            Self::Varying
        } else if first <= 0.0 {
            Self::Empty
        } else {
            Self::Uniform(first)
        }
    }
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
    let solid = match &draw.brush {
        Brush::Solid(color) if color.a() <= 0.0 => return,
        Brush::Solid(color) => Some(color_to_rgba(*color)),
        _ => None,
    };
    let (shape, clip) = placed_shadow(draw);
    let Some(bounds) = clip_rect_to_bounds(shape.bounds(), clip, target) else {
        return;
    };
    let snap = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
    let paint = ShapePaint::<P>::new(
        BrushSampler::new(&draw.brush, draw.brush_area.translate(snap.x, snap.y)),
        draw.snap_anchor.map_or_default(snapped_anchor_origin),
        draw.blend_mode,
    );
    // Rows alike in what their y gives the coverage take the same coverage
    // at every x: a band of columns computes it for the first of them only.
    let mut covered = [0.0_f32; SHADOW_COLUMNS];
    let mut uniform_cache: Option<(u32, P::Paint, Option<BlendTable>)> = None;
    for start in (bounds.min_x..bounds.max_x).step_by(SHADOW_COLUMNS) {
        let end = bounds.max_x.min(start + SHADOW_COLUMNS as i32);
        let covered = &mut covered[..(end - start) as usize];
        let mut computed = None;
        let mut band = BandCoverage::Empty;
        for py in bounds.min_y..bounds.max_y {
            let center_y = py as f32 + 0.5;
            let key = shape.row_key(center_y);
            if computed != Some(key) {
                shape.row_coverage(start..end, center_y, covered);
                band = BandCoverage::of(covered);
                computed = Some(key);
            }
            match (band, solid) {
                (BandCoverage::Empty, _) => {}
                (BandCoverage::Uniform(coverage), Some([red, green, blue, alpha])) => {
                    let bits = coverage.to_bits();
                    if !matches!(uniform_cache, Some((seen, _, _)) if seen == bits) {
                        let color = [red, green, blue, alpha * coverage];
                        uniform_cache = Some((bits, P::paint(color, draw.blend_mode), None));
                    }
                    if let Some((_, uniform, table)) = uniform_cache.as_mut() {
                        P::blend_run(target.row(py, start, end), *uniform, table, diagnostics);
                    }
                }
                _ => {
                    let pixels = target.row(py, start, end).iter_mut();
                    for ((dst, &coverage), px) in pixels.zip(&*covered).zip(start..) {
                        if coverage > 0.0 {
                            let center = Point::new(px as f32 + 0.5, center_y);
                            paint.blend(dst, center, coverage, diagnostics);
                        }
                    }
                }
            }
        }
    }
}
