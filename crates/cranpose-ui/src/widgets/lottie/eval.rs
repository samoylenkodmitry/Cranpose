use cranpose_ui_graphics::Point;

use super::model::{
    AnimColor, AnimFloats, AnimPath, AnimPosition, AnimScalar, AnimValue, AnimVec2, BezierPath,
    Keyframe, Layer, Transform,
};

// 2D affine matrix `[a, b, c, d, tx, ty]`:
// x' = a*x + c*y + tx
// y' = b*x + d*y + ty
#[derive(Clone, Copy, Debug)]
pub(super) struct Mat2D(pub(super) [f32; 6]);

impl Mat2D {
    pub(super) const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub(super) fn translate(tx: f32, ty: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, tx, ty])
    }

    pub(super) fn scale(sx: f32, sy: f32) -> Self {
        Self([sx, 0.0, 0.0, sy, 0.0, 0.0])
    }

    pub(super) fn rotate_deg(degrees: f32) -> Self {
        if degrees.abs() < 1e-6 {
            return Self::IDENTITY;
        }
        let rad = degrees.to_radians();
        let (s, c) = rad.sin_cos();
        Self([c, s, -s, c, 0.0, 0.0])
    }

    pub(super) fn skew_deg(skew_deg: f32, axis_deg: f32) -> Self {
        if skew_deg.abs() < 1e-6 {
            return Self::IDENTITY;
        }
        let t = (-skew_deg).to_radians().tan();
        let shear = Self([1.0, 0.0, t, 1.0, 0.0, 0.0]);
        if axis_deg.abs() < 1e-6 {
            shear
        } else {
            Self::rotate_deg(-axis_deg)
                .mul(shear)
                .mul(Self::rotate_deg(axis_deg))
        }
    }

    pub(super) fn mul(self, rhs: Self) -> Self {
        let [a1, b1, c1, d1, tx1, ty1] = self.0;
        let [a2, b2, c2, d2, tx2, ty2] = rhs.0;
        Self([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * tx2 + c1 * ty2 + tx1,
            b1 * tx2 + d1 * ty2 + ty1,
        ])
    }

    #[inline]
    pub(super) fn map_point(self, x: f32, y: f32) -> Point {
        let [a, b, c, d, tx, ty] = self.0;
        Point::new(a * x + c * y + tx, b * x + d * y + ty)
    }

    pub(super) fn avg_scale(self) -> f32 {
        let [a, b, c, d, _, _] = self.0;
        let sx = (a * a + b * b).sqrt();
        let sy = (c * c + d * d).sqrt();
        0.5 * (sx + sy)
    }
}

pub(super) fn eval_transform(transform: &Transform, frame: f32) -> (Mat2D, f32) {
    let anchor = eval_vec2(&transform.anchor, frame);
    let pos = eval_position(&transform.position, frame);
    let scale = eval_vec2(&transform.scale, frame);
    let rot = eval_scalar(&transform.rotation, frame);
    let skew = eval_scalar(&transform.skew, frame);
    let skew_axis = eval_scalar(&transform.skew_axis, frame);
    let opacity = (eval_scalar(&transform.opacity, frame) / 100.0).clamp(0.0, 1.0);

    let mat = Mat2D::translate(pos[0], pos[1])
        .mul(Mat2D::rotate_deg(rot))
        .mul(Mat2D::skew_deg(skew, skew_axis))
        .mul(Mat2D::scale(scale[0] / 100.0, scale[1] / 100.0))
        .mul(Mat2D::translate(-anchor[0], -anchor[1]));
    (mat, opacity)
}

pub(super) fn layer_world_matrix(layers: &[Layer], layer_idx: usize, frame: f32) -> (Mat2D, f32) {
    let (local_mat, local_opacity) = eval_transform(&layers[layer_idx].transform, frame);
    let mut chain: [Mat2D; 16] = [Mat2D::IDENTITY; 16];
    let mut count = 0usize;
    let mut parent_id = layers[layer_idx].parent;
    while let Some(pid) = parent_id
        && count < chain.len()
    {
        let Some(parent_layer) = layers.iter().find(|layer| layer.index == Some(pid)) else {
            break;
        };
        let (pmat, _) = eval_transform(&parent_layer.transform, frame);
        chain[count] = pmat;
        count += 1;
        parent_id = parent_layer.parent;
    }
    let mut world = Mat2D::IDENTITY;
    for mat in chain[..count].iter().rev() {
        world = world.mul(*mat);
    }
    (world.mul(local_mat), local_opacity)
}

pub(super) fn eval_scalar(anim: &AnimScalar, frame: f32) -> f32 {
    eval_anim(anim, frame, |kf, end, t| lerp(kf.start, *end, t))
}

pub(super) fn eval_vec2(anim: &AnimVec2, frame: f32) -> [f32; 2] {
    eval_anim(anim, frame, |kf, end, t| {
        if let (Some(so), Some(si)) = (kf.spatial_out, kf.spatial_in)
            && (so[0].abs() > 1e-4
                || so[1].abs() > 1e-4
                || si[0].abs() > 1e-4
                || si[1].abs() > 1e-4)
        {
            let p0 = kf.start;
            let p1 = [p0[0] + so[0], p0[1] + so[1]];
            let p2 = [end[0] + si[0], end[1] + si[1]];
            let p3 = *end;
            return eval_cubic_2d(p0, p1, p2, p3, t);
        }
        [lerp(kf.start[0], end[0], t), lerp(kf.start[1], end[1], t)]
    })
}

pub(super) fn eval_position(pos: &AnimPosition, frame: f32) -> [f32; 2] {
    match pos {
        AnimPosition::Combined(vec) => eval_vec2(vec, frame),
        AnimPosition::Split { x, y } => [eval_scalar(x, frame), eval_scalar(y, frame)],
    }
}

pub(super) fn eval_color(anim: &AnimColor, frame: f32) -> [f32; 4] {
    eval_anim(anim, frame, |kf, end, t| {
        [
            lerp(kf.start[0], end[0], t),
            lerp(kf.start[1], end[1], t),
            lerp(kf.start[2], end[2], t),
            lerp(kf.start[3], end[3], t),
        ]
    })
}

pub(super) fn eval_floats(anim: &AnimFloats, frame: f32) -> Vec<f32> {
    eval_anim(anim, frame, |kf, end, t| {
        let len = kf.start.len().min(end.len());
        let mut out = Vec::with_capacity(len);
        for idx in 0..len {
            out.push(lerp(kf.start[idx], end[idx], t));
        }
        out
    })
}

pub(super) fn eval_path(anim: &AnimPath, frame: f32) -> BezierPath {
    eval_anim(anim, frame, |kf, end, t| {
        let n = kf.start.vertices.len().min(end.vertices.len());
        let mut vertices = Vec::with_capacity(n);
        let mut in_tangents = Vec::with_capacity(n);
        let mut out_tangents = Vec::with_capacity(n);
        for idx in 0..n {
            vertices.push(lerp_vec2(kf.start.vertices[idx], end.vertices[idx], t));
            let in_a = kf.start.in_tangents.get(idx).copied().unwrap_or([0.0, 0.0]);
            let in_b = end.in_tangents.get(idx).copied().unwrap_or([0.0, 0.0]);
            in_tangents.push(lerp_vec2(in_a, in_b, t));
            let out_a = kf
                .start
                .out_tangents
                .get(idx)
                .copied()
                .unwrap_or([0.0, 0.0]);
            let out_b = end.out_tangents.get(idx).copied().unwrap_or([0.0, 0.0]);
            out_tangents.push(lerp_vec2(out_a, out_b, t));
        }
        BezierPath {
            vertices,
            in_tangents,
            out_tangents,
            closed: kf.start.closed,
        }
    })
}

fn eval_anim<T: Clone>(
    anim: &AnimValue<T>,
    frame: f32,
    interpolate: impl Fn(&Keyframe<T>, &T, f32) -> T,
) -> T {
    match anim {
        AnimValue::Static(val) => val.clone(),
        AnimValue::Animated(keyframes) => {
            let Some(first) = keyframes.first() else {
                unreachable!("parser only constructs non-empty keyframe lists");
            };
            if frame <= first.time || keyframes.len() == 1 {
                return first.start.clone();
            }
            let last = &keyframes[keyframes.len() - 1];
            if frame >= last.time {
                return last.end.clone().unwrap_or_else(|| last.start.clone());
            }
            let idx = keyframes
                .partition_point(|kf| kf.time <= frame)
                .saturating_sub(1);
            let kf = &keyframes[idx];
            let next = &keyframes[idx + 1];
            if kf.hold {
                return kf.start.clone();
            }
            let span = next.time - kf.time;
            if span <= 1e-6 {
                return kf.start.clone();
            }
            let u = ((frame - kf.time) / span).clamp(0.0, 1.0);
            let eased = cubic_bezier_y(
                u,
                kf.out_tangent[0],
                kf.out_tangent[1],
                kf.in_tangent[0],
                kf.in_tangent[1],
            );
            let end = kf.end.as_ref().unwrap_or(&next.start);
            interpolate(kf, end, eased)
        }
    }
}

#[inline]
pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_vec2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t)]
}

fn eval_cubic_2d(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let mt = 1.0 - t;
    let mt2 = mt * mt;
    let t2 = t * t;
    let c0 = mt2 * mt;
    let c1 = 3.0 * mt2 * t;
    let c2 = 3.0 * mt * t2;
    let c3 = t2 * t;
    [
        c0 * p0[0] + c1 * p1[0] + c2 * p2[0] + c3 * p3[0],
        c0 * p0[1] + c1 * p1[1] + c2 * p2[1] + c3 * p3[1],
    ]
}

// Solves cubic bezier easing B_x(s) = x for s in [0, 1] and returns B_y(s).
pub(super) fn cubic_bezier_y(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    if (x1 - y1).abs() < 1e-5 && (x2 - y2).abs() < 1e-5 {
        return x;
    }
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let sample_x = |s: f32| ((ax * s + bx) * s + cx) * s;
    let deriv_x = |s: f32| (3.0 * ax * s + 2.0 * bx) * s + cx;

    let mut s = x;
    for _ in 0..6 {
        let err = sample_x(s) - x;
        if err.abs() < 1e-5 {
            break;
        }
        let d = deriv_x(s);
        if d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    if (sample_x(s) - x).abs() > 1e-4 {
        let mut lo = 0.0f32;
        let mut hi = 1.0f32;
        s = x;
        for _ in 0..10 {
            let err = sample_x(s) - x;
            if err < 0.0 {
                lo = s;
            } else {
                hi = s;
            }
            s = 0.5 * (lo + hi);
        }
    }
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;
    ((ay * s + by) * s + cy) * s
}
