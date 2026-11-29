//! Vector math on arrays of three floats.

pub(crate) fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn scale(a: [f32; 3], factor: f32) -> [f32; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn normalize(a: [f32; 3]) -> [f32; 3] {
    scale(a, 1.0 / dot(a, a).sqrt())
}

// The part of `a` at right angles to the unit vector `direction`.
pub(crate) fn perpendicular(a: [f32; 3], direction: [f32; 3]) -> [f32; 3] {
    sub(a, scale(direction, dot(a, direction)))
}

// The unit direction of `a` at right angles to the unit vector `direction`, or `None` when `a` is
// zero or lies along `direction`.
pub(crate) fn perpendicular_unit(a: [f32; 3], direction: [f32; 3]) -> Option<[f32; 3]> {
    let a_sq = dot(a, a);
    if a_sq <= 1e-12 {
        return None;
    }
    let perp = perpendicular(a, direction);
    (dot(perp, perp) > 1e-8 * a_sq).then(|| normalize(perp))
}

// The point `share` of the way from `from` to `to`.
#[cfg(any(test, headset))]
pub(crate) fn lerp(from: [f32; 3], to: [f32; 3], share: f32) -> [f32; 3] {
    add(from, scale(sub(to, from), share))
}
