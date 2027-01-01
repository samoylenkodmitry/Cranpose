// A hash of a point and value noise from it, for the explainer's shaders.

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = p - cell;
    let s = f * f * (3.0 - 2.0 * f);
    // `hash` of the cell's four corners at once, row by row.
    let x = fract((cell.x + vec2<f32>(0.0, 1.0)) * 0.1031).xyxy;
    let y = fract((cell.y + vec2<f32>(0.0, 1.0)) * 0.1030).xxyy;
    let d = x * (y + 33.33) + y * (x + 33.33);
    let r = x + d;
    let corners = fract((r + (y + d)) * r);
    let rows = mix(corners.xz, corners.yw, s.x);
    return mix(rows.x, rows.y, s.y);
}
