use std::{f32::consts::FRAC_PI_2, sync::Arc};

use cranpose_ui_graphics::{
    Brush, Color, DashPathEffect, DrawScope, DrawStyle, Path, PathContour, PathFillRule, Point,
    Stroke, TileMode,
};

use super::{
    eval::{
        Mat2D, eval_color, eval_floats, eval_path, eval_scalar, eval_transform, eval_vec2,
        layer_world_matrix, lerp,
    },
    model::{
        BezierPath, DashKind, GradientData, Layer, LayerKind, LottieDocument, ShapeItem,
        StrokeStyle,
    },
};

const MAX_PRECOMP_DEPTH: usize = 8;
const KAPPA: f32 = 0.552_284_8;

#[derive(Clone, Copy)]
struct TrimSpec {
    start: f32,
    end: f32,
    offset: f32,
    simultaneous: bool,
}

#[derive(Clone, Copy)]
struct RenderCtx<'a> {
    doc: &'a LottieDocument,
    frame: f32,
    mat: Mat2D,
    opacity: f32,
    depth: usize,
}

pub(super) fn draw_document(doc: &LottieDocument, frame: f32, scope: &mut dyn DrawScope) {
    let size = scope.size();
    if size.width <= 0.0 || size.height <= 0.0 || doc.width <= 0.0 || doc.height <= 0.0 {
        return;
    }
    let scale = (size.width / doc.width).min(size.height / doc.height);
    let tx = (size.width - doc.width * scale) * 0.5;
    let ty = (size.height - doc.height * scale) * 0.5;
    let root_mat = Mat2D::translate(tx, ty).mul(Mat2D::scale(scale, scale));
    let ctx = RenderCtx {
        doc,
        frame,
        mat: root_mat,
        opacity: 1.0,
        depth: 0,
    };
    draw_layers(&doc.layers, ctx, scope);
}

fn draw_layers(layers: &[Layer], ctx: RenderCtx<'_>, scope: &mut dyn DrawScope) {
    for (idx, layer) in layers.iter().enumerate().rev() {
        if layer.hidden || ctx.frame < layer.in_point || ctx.frame >= layer.out_point {
            continue;
        }
        let (world_mat, layer_opacity) = layer_world_matrix(layers, idx, ctx.frame);
        let opacity = ctx.opacity * layer_opacity;
        if opacity <= 0.001 {
            continue;
        }
        let layer_ctx = RenderCtx {
            mat: ctx.mat.mul(world_mat),
            opacity,
            ..ctx
        };
        draw_layer(layer, layer_ctx, scope);
    }
}

fn draw_layer(layer: &Layer, ctx: RenderCtx<'_>, scope: &mut dyn DrawScope) {
    match &layer.kind {
        LayerKind::Null => {}
        LayerKind::Solid {
            color,
            width,
            height,
        } => {
            if *width <= 0.0 || *height <= 0.0 {
                return;
            }
            let mut path = Path::new();
            path.move_to(ctx.mat.map_point(0.0, 0.0));
            path.line_to(ctx.mat.map_point(*width, 0.0));
            path.line_to(ctx.mat.map_point(*width, *height));
            path.line_to(ctx.mat.map_point(0.0, *height));
            path.close();
            let tinted = Color::rgba(color.0, color.1, color.2, color.3 * ctx.opacity);
            scope.draw_path(&path, Brush::solid(tinted), DrawStyle::Fill);
        }
        LayerKind::Precomp {
            ref_id,
            start_time,
            stretch,
            time_remap,
        } => {
            if ctx.depth >= MAX_PRECOMP_DEPTH {
                return;
            }
            let Some(asset) = ctx.doc.precomps.iter().find(|asset| asset.id == *ref_id) else {
                return;
            };
            let sub_frame = match time_remap {
                Some(remap) => eval_scalar(remap, ctx.frame) * ctx.doc.frame_rate,
                None => (ctx.frame - *start_time) / *stretch,
            };
            let sub_ctx = RenderCtx {
                frame: sub_frame,
                depth: ctx.depth + 1,
                ..ctx
            };
            draw_layers(&asset.layers, sub_ctx, scope);
        }
        LayerKind::Shape { items } => {
            draw_shape_group(items, ctx, None, scope);
        }
    }
}

fn draw_shape_group(
    items: &[ShapeItem],
    ctx: RenderCtx<'_>,
    inherited_trim: Option<TrimSpec>,
    scope: &mut dyn DrawScope,
) {
    let mut group_mat = ctx.mat;
    let mut group_opacity = ctx.opacity;
    let mut local_trim = inherited_trim;
    let mut repeater: Option<(usize, f32, &super::model::Transform, f32, f32)> = None;

    for item in items {
        match item {
            ShapeItem::Transform(tr) => {
                let (mat, op) = eval_transform(tr, ctx.frame);
                group_mat = group_mat.mul(mat);
                group_opacity *= op;
            }
            ShapeItem::Trim {
                start,
                end,
                offset,
                simultaneous,
                hidden,
            } if !*hidden => {
                local_trim = Some(TrimSpec {
                    start: eval_scalar(start, ctx.frame) / 100.0,
                    end: eval_scalar(end, ctx.frame) / 100.0,
                    offset: eval_scalar(offset, ctx.frame) / 360.0,
                    simultaneous: *simultaneous,
                });
            }
            ShapeItem::Repeater {
                copies,
                offset,
                transform,
                start_opacity,
                end_opacity,
                hidden,
            } if !*hidden => {
                let count = eval_scalar(copies, ctx.frame).round().clamp(0.0, 64.0) as usize;
                let off = eval_scalar(offset, ctx.frame);
                let so = (eval_scalar(start_opacity, ctx.frame) / 100.0).clamp(0.0, 1.0);
                let eo = (eval_scalar(end_opacity, ctx.frame) / 100.0).clamp(0.0, 1.0);
                repeater = Some((count, off, transform, so, eo));
            }
            _ => {}
        }
    }

    if group_opacity <= 0.001 {
        return;
    }

    let base_ctx = RenderCtx {
        mat: group_mat,
        opacity: group_opacity,
        ..ctx
    };

    if let Some((copies, offset, rep_tr, start_op, end_op)) = repeater {
        let (step_mat, _) = eval_transform(rep_tr, ctx.frame);
        for copy in (0..copies).rev() {
            let factor = copy as f32 + offset;
            let copy_mat = repeat_matrix(base_ctx.mat, step_mat, factor);
            let t = if copies > 1 {
                copy as f32 / (copies - 1) as f32
            } else {
                0.0
            };
            let copy_ctx = RenderCtx {
                mat: copy_mat,
                opacity: base_ctx.opacity * lerp(start_op, end_op, t),
                ..base_ctx
            };
            draw_group_items(items, copy_ctx, local_trim, scope);
        }
        return;
    }

    draw_group_items(items, base_ctx, local_trim, scope);
}

fn repeat_matrix(base: Mat2D, step: Mat2D, factor: f32) -> Mat2D {
    let steps = factor.round() as i32;
    let mut mat = base;
    if steps > 0 {
        for _ in 0..steps.min(64) {
            mat = mat.mul(step);
        }
    }
    mat
}

fn draw_group_items(
    items: &[ShapeItem],
    ctx: RenderCtx<'_>,
    trim: Option<TrimSpec>,
    scope: &mut dyn DrawScope,
) {
    // Painter order in Lottie is bottom-to-top (reverse of item array).
    // Each fill/stroke paints the geometry items declared before it in this group.
    for (idx, item) in items.iter().enumerate().rev() {
        match item {
            ShapeItem::Group {
                items: child_items,
                hidden,
            } if !*hidden => {
                draw_shape_group(child_items, ctx, trim, scope);
            }
            ShapeItem::Fill {
                color,
                opacity,
                fill_rule,
                hidden,
            } if !*hidden => {
                let brush = solid_brush(color, opacity, ctx);
                if let Some(path) = collect_group_path(&items[..idx], ctx, trim) {
                    paint_fill(scope, &path, brush, *fill_rule);
                }
            }
            ShapeItem::GradientFill {
                gradient,
                opacity,
                fill_rule,
                hidden,
            } if !*hidden => {
                if let Some(brush) = gradient_brush(gradient, opacity, ctx)
                    && let Some(path) = collect_group_path(&items[..idx], ctx, trim)
                {
                    paint_fill(scope, &path, brush, *fill_rule);
                }
            }
            ShapeItem::Stroke {
                color,
                opacity,
                style,
                hidden,
            } if !*hidden => {
                let brush = solid_brush(color, opacity, ctx);
                if let Some(path) = collect_group_path(&items[..idx], ctx, trim) {
                    paint_stroke(scope, &path, brush, style, ctx);
                }
            }
            ShapeItem::GradientStroke {
                gradient,
                opacity,
                style,
                hidden,
            } if !*hidden => {
                if let Some(brush) = gradient_brush(gradient, opacity, ctx)
                    && let Some(path) = collect_group_path(&items[..idx], ctx, trim)
                {
                    paint_stroke(scope, &path, brush, style, ctx);
                }
            }
            _ => {}
        }
    }
}

fn collect_group_path(
    items: &[ShapeItem],
    ctx: RenderCtx<'_>,
    trim: Option<TrimSpec>,
) -> Option<Path> {
    let mut path = Path::new();
    collect_geometry_into(items, ctx, &mut path);
    if path.is_empty() {
        return None;
    }
    match trim {
        Some(spec) => Some(apply_trim(&path, spec)),
        None => Some(path),
    }
}

fn collect_geometry_into(items: &[ShapeItem], ctx: RenderCtx<'_>, out: &mut Path) {
    for item in items {
        match item {
            ShapeItem::Path { shape, hidden } if !*hidden => {
                let bezier = eval_path(shape, ctx.frame);
                append_bezier(&bezier, ctx.mat, out);
            }
            ShapeItem::Rect {
                position,
                size,
                radius,
                hidden,
            } if !*hidden => {
                let pos = eval_vec2(position, ctx.frame);
                let sz = eval_vec2(size, ctx.frame);
                let r = eval_scalar(radius, ctx.frame);
                append_rect(pos, sz, r, ctx.mat, out);
            }
            ShapeItem::Ellipse {
                position,
                size,
                hidden,
            } if !*hidden => {
                let pos = eval_vec2(position, ctx.frame);
                let sz = eval_vec2(size, ctx.frame);
                append_ellipse(pos, sz, ctx.mat, out);
            }
            ShapeItem::Polystar {
                is_star,
                points,
                position,
                rotation,
                outer_radius,
                inner_radius,
                hidden,
            } if !*hidden => {
                let params = PolystarParams {
                    is_star: *is_star,
                    points: eval_scalar(points, ctx.frame),
                    pos: eval_vec2(position, ctx.frame),
                    rotation_deg: eval_scalar(rotation, ctx.frame),
                    outer_r: eval_scalar(outer_radius, ctx.frame),
                    inner_r: eval_scalar(inner_radius, ctx.frame),
                };
                append_polystar(params, ctx.mat, out);
            }
            ShapeItem::Group {
                items: child_items,
                hidden,
            } if !*hidden => {
                let mut child_mat = ctx.mat;
                for child in child_items {
                    if let ShapeItem::Transform(tr) = child {
                        let (m, _) = eval_transform(tr, ctx.frame);
                        child_mat = child_mat.mul(m);
                    }
                }
                collect_geometry_into(
                    child_items,
                    RenderCtx {
                        mat: child_mat,
                        ..ctx
                    },
                    out,
                );
            }
            _ => {}
        }
    }
}

fn append_bezier(bezier: &BezierPath, mat: Mat2D, out: &mut Path) {
    let n = bezier.vertices.len();
    if n < 2 {
        return;
    }
    let v0 = bezier.vertices[0];
    out.move_to(mat.map_point(v0[0], v0[1]));
    let seg_count = if bezier.closed { n } else { n - 1 };
    for idx in 0..seg_count {
        let next = (idx + 1) % n;
        let p0 = bezier.vertices[idx];
        let p3 = bezier.vertices[next];
        let out_tan = bezier.out_tangents.get(idx).copied().unwrap_or([0.0, 0.0]);
        let in_tan = bezier.in_tangents.get(next).copied().unwrap_or([0.0, 0.0]);
        if out_tan[0].abs() < 1e-4
            && out_tan[1].abs() < 1e-4
            && in_tan[0].abs() < 1e-4
            && in_tan[1].abs() < 1e-4
        {
            out.line_to(mat.map_point(p3[0], p3[1]));
        } else {
            let c1 = mat.map_point(p0[0] + out_tan[0], p0[1] + out_tan[1]);
            let c2 = mat.map_point(p3[0] + in_tan[0], p3[1] + in_tan[1]);
            let end = mat.map_point(p3[0], p3[1]);
            out.cubic_to(c1, c2, end);
        }
    }
    if bezier.closed {
        out.close();
    }
}

fn append_rect(pos: [f32; 2], size: [f32; 2], radius: f32, mat: Mat2D, out: &mut Path) {
    let hw = size[0] * 0.5;
    let hh = size[1] * 0.5;
    if hw <= 0.0 || hh <= 0.0 {
        return;
    }
    let r = radius.clamp(0.0, hw.min(hh));
    let left = pos[0] - hw;
    let right = pos[0] + hw;
    let top = pos[1] - hh;
    let bottom = pos[1] + hh;
    if r <= 1e-3 {
        out.move_to(mat.map_point(right, top));
        out.line_to(mat.map_point(right, bottom));
        out.line_to(mat.map_point(left, bottom));
        out.line_to(mat.map_point(left, top));
        out.close();
        return;
    }
    let k = r * KAPPA;
    out.move_to(mat.map_point(right, top + r));
    out.line_to(mat.map_point(right, bottom - r));
    out.cubic_to(
        mat.map_point(right, bottom - r + k),
        mat.map_point(right - r + k, bottom),
        mat.map_point(right - r, bottom),
    );
    out.line_to(mat.map_point(left + r, bottom));
    out.cubic_to(
        mat.map_point(left + r - k, bottom),
        mat.map_point(left, bottom - r + k),
        mat.map_point(left, bottom - r),
    );
    out.line_to(mat.map_point(left, top + r));
    out.cubic_to(
        mat.map_point(left, top + r - k),
        mat.map_point(left + r - k, top),
        mat.map_point(left + r, top),
    );
    out.line_to(mat.map_point(right - r, top));
    out.cubic_to(
        mat.map_point(right - r + k, top),
        mat.map_point(right, top + r - k),
        mat.map_point(right, top + r),
    );
    out.close();
}

fn append_ellipse(pos: [f32; 2], size: [f32; 2], mat: Mat2D, out: &mut Path) {
    let rx = size[0] * 0.5;
    let ry = size[1] * 0.5;
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let (cx, cy) = (pos[0], pos[1]);
    out.move_to(mat.map_point(cx, cy - ry));
    out.cubic_to(
        mat.map_point(cx + kx, cy - ry),
        mat.map_point(cx + rx, cy - ky),
        mat.map_point(cx + rx, cy),
    );
    out.cubic_to(
        mat.map_point(cx + rx, cy + ky),
        mat.map_point(cx + kx, cy + ry),
        mat.map_point(cx, cy + ry),
    );
    out.cubic_to(
        mat.map_point(cx - kx, cy + ry),
        mat.map_point(cx - rx, cy + ky),
        mat.map_point(cx - rx, cy),
    );
    out.cubic_to(
        mat.map_point(cx - rx, cy - ky),
        mat.map_point(cx - kx, cy - ry),
        mat.map_point(cx, cy - ry),
    );
    out.close();
}

struct PolystarParams {
    is_star: bool,
    points: f32,
    pos: [f32; 2],
    rotation_deg: f32,
    outer_r: f32,
    inner_r: f32,
}

fn append_polystar(params: PolystarParams, mat: Mat2D, out: &mut Path) {
    let count = params.points.round().clamp(3.0, 64.0) as usize;
    let total = if params.is_star { count * 2 } else { count };
    let base_angle = params.rotation_deg.to_radians() - FRAC_PI_2;
    let step = std::f32::consts::TAU / total as f32;
    for idx in 0..total {
        let r = if params.is_star && idx % 2 == 1 {
            params.inner_r
        } else {
            params.outer_r
        };
        let angle = base_angle + step * idx as f32;
        let (s, c) = angle.sin_cos();
        let pt = mat.map_point(params.pos[0] + c * r, params.pos[1] + s * r);
        if idx == 0 {
            out.move_to(pt);
        } else {
            out.line_to(pt);
        }
    }
    out.close();
}

fn apply_trim(path: &Path, spec: TrimSpec) -> Path {
    let s = spec.start.clamp(0.0, 1.0);
    let e = spec.end.clamp(0.0, 1.0);
    let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
    let span = hi - lo;
    if span <= 1e-5 {
        return Path::new();
    }
    if span >= 1.0 - 1e-5 {
        return path.clone();
    }
    let start_frac = (lo + spec.offset).rem_euclid(1.0);
    let end_frac = (hi + spec.offset).rem_euclid(1.0);
    let mut out = Path::new();
    if spec.simultaneous {
        for contour in path.contours() {
            let len = contour_length(contour);
            if len > 1e-5 {
                slice_contour_wrapped(contour, start_frac * len, end_frac * len, len, &mut out);
            }
        }
    } else {
        let total_len: f32 = path.contours().iter().map(contour_length).sum();
        if total_len <= 1e-5 {
            return out;
        }
        let mut cursor = 0.0;
        let segs = wrapped_ranges(start_frac * total_len, end_frac * total_len, total_len);
        for contour in path.contours() {
            let len = contour_length(contour);
            for (r0, r1) in segs {
                let a = (r0 - cursor).max(0.0);
                let b = (r1 - cursor).min(len);
                if b > a + 1e-5 {
                    slice_contour(contour, a, b, &mut out);
                }
            }
            cursor += len;
        }
    }
    out
}

fn wrapped_ranges(start: f32, end: f32, total: f32) -> [(f32, f32); 2] {
    if start < end {
        [(start, end), (0.0, 0.0)]
    } else {
        [(start, total), (0.0, end)]
    }
}

fn slice_contour_wrapped(contour: &PathContour, start: f32, end: f32, total: f32, out: &mut Path) {
    for (r0, r1) in wrapped_ranges(start, end, total) {
        if r1 > r0 + 1e-5 {
            slice_contour(contour, r0, r1, out);
        }
    }
}

fn contour_length(contour: &PathContour) -> f32 {
    if contour.points.len() < 2 {
        return 0.0;
    }
    let mut total = 0.0;
    for pair in contour.points.windows(2) {
        total += (pair[1] - pair[0]).distance();
    }
    if contour.closed
        && let (Some(&first), Some(&last)) = (contour.points.first(), contour.points.last())
    {
        total += (first - last).distance();
    }
    total
}

fn slice_contour(contour: &PathContour, start: f32, end: f32, out: &mut Path) {
    if contour.points.len() < 2 {
        return;
    }
    let seg_count = if contour.closed {
        contour.points.len()
    } else {
        contour.points.len() - 1
    };
    let mut acc = 0.0;
    let mut started = false;
    for idx in 0..seg_count {
        let p0 = contour.points[idx];
        let p1 = contour.points[(idx + 1) % contour.points.len()];
        let seg_len = (p1 - p0).distance();
        if seg_len <= 1e-6 {
            continue;
        }
        let seg_end = acc + seg_len;
        if seg_end >= start && acc <= end {
            let t0 = ((start - acc) / seg_len).clamp(0.0, 1.0);
            let t1 = ((end - acc) / seg_len).clamp(0.0, 1.0);
            let q0 = Point::new(lerp(p0.x, p1.x, t0), lerp(p0.y, p1.y, t0));
            let q1 = Point::new(lerp(p0.x, p1.x, t1), lerp(p0.y, p1.y, t1));
            if !started {
                out.move_to(q0);
                started = true;
            }
            out.line_to(q1);
        }
        acc = seg_end;
        if acc >= end {
            break;
        }
    }
}

fn solid_brush(
    color: &super::model::AnimColor,
    opacity: &super::model::AnimScalar,
    ctx: RenderCtx<'_>,
) -> Brush {
    let rgba = eval_color(color, ctx.frame);
    let op = (eval_scalar(opacity, ctx.frame) / 100.0).clamp(0.0, 1.0) * ctx.opacity;
    Brush::solid(Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3] * op))
}

fn gradient_brush(
    gradient: &GradientData,
    opacity: &super::model::AnimScalar,
    ctx: RenderCtx<'_>,
) -> Option<Brush> {
    let raw = eval_floats(&gradient.stops, ctx.frame);
    let count = gradient.color_count.min(raw.len() / 4);
    if count == 0 {
        return None;
    }
    let op = (eval_scalar(opacity, ctx.frame) / 100.0).clamp(0.0, 1.0) * ctx.opacity;
    let alpha_slice = &raw[count * 4..];
    let mut colors = Vec::with_capacity(count);
    let mut stops = Vec::with_capacity(count);
    for idx in 0..count {
        let base = idx * 4;
        let pos = raw[base].clamp(0.0, 1.0);
        let alpha = sample_alpha_stops(alpha_slice, pos) * op;
        stops.push(pos);
        colors.push(Color::rgba(
            raw[base + 1].clamp(0.0, 1.0),
            raw[base + 2].clamp(0.0, 1.0),
            raw[base + 3].clamp(0.0, 1.0),
            alpha.clamp(0.0, 1.0),
        ));
    }
    let s = eval_vec2(&gradient.start, ctx.frame);
    let e = eval_vec2(&gradient.end, ctx.frame);
    let start = ctx.mat.map_point(s[0], s[1]);
    let end = ctx.mat.map_point(e[0], e[1]);
    let colors: Arc<[Color]> = colors.into();
    let stops: Arc<[f32]> = stops.into();
    if gradient.radial {
        let radius = (end - start).distance().max(1e-3);
        Some(Brush::RadialGradient {
            colors,
            stops: Some(stops),
            center: start,
            radius,
            tile_mode: TileMode::Clamp,
        })
    } else {
        Some(Brush::LinearGradient {
            colors,
            stops: Some(stops),
            start,
            end,
            tile_mode: TileMode::Clamp,
        })
    }
}

fn sample_alpha_stops(alpha_slice: &[f32], pos: f32) -> f32 {
    let pairs = alpha_slice.len() / 2;
    if pairs == 0 {
        return 1.0;
    }
    if pos <= alpha_slice[0] || pairs == 1 {
        return alpha_slice[1].clamp(0.0, 1.0);
    }
    for idx in 0..(pairs - 1) {
        let p0 = alpha_slice[idx * 2];
        let a0 = alpha_slice[idx * 2 + 1];
        let p1 = alpha_slice[(idx + 1) * 2];
        let a1 = alpha_slice[(idx + 1) * 2 + 1];
        if pos <= p1 {
            let span = p1 - p0;
            if span <= 1e-6 {
                return a0.clamp(0.0, 1.0);
            }
            return lerp(a0, a1, (pos - p0) / span).clamp(0.0, 1.0);
        }
    }
    alpha_slice[(pairs - 1) * 2 + 1].clamp(0.0, 1.0)
}

fn paint_fill(scope: &mut dyn DrawScope, path: &Path, brush: Brush, fill_rule: PathFillRule) {
    if !brush.paints() {
        return;
    }
    if fill_rule == PathFillRule::EvenOdd {
        scope.draw_vector_path(&path.to_vector_path(PathFillRule::EvenOdd), brush);
    } else {
        scope.draw_path(path, brush, DrawStyle::Fill);
    }
}

fn paint_stroke(
    scope: &mut dyn DrawScope,
    path: &Path,
    brush: Brush,
    style: &StrokeStyle,
    ctx: RenderCtx<'_>,
) {
    if !brush.paints() {
        return;
    }
    let scale = ctx.mat.avg_scale();
    let width = eval_scalar(&style.width, ctx.frame) * scale;
    if width <= 0.01 {
        return;
    }
    let stroke = Stroke::new(width).with_cap(style.cap).with_join(style.join);
    if style.dashes.is_empty() {
        scope.draw_path(path, brush, DrawStyle::Stroke(stroke));
        return;
    }
    let mut intervals = Vec::new();
    let mut phase = 0.0;
    for dash in &style.dashes {
        let val = eval_scalar(&dash.value, ctx.frame) * scale;
        match dash.kind {
            DashKind::Offset => phase = val,
            DashKind::Dash | DashKind::Gap => intervals.push(val.max(0.0)),
        }
    }
    if intervals.len() == 1 {
        intervals.push(intervals[0]);
    }
    if intervals.len() >= 2 {
        let effect = DashPathEffect::new(&intervals, phase);
        scope.draw_path(path, brush, DrawStyle::DashedStroke(stroke, effect));
    } else {
        scope.draw_path(path, brush, DrawStyle::Stroke(stroke));
    }
}
