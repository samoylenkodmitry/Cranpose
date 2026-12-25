// The outlines of rounded rects.

use super::placement::Point;

// The steps each corner's arc takes: enough that the chords of the
// largest stay within about a tenth of a pixel of its circle, and none at
// a sharp corner, which every ring of a record keeps sharp, so the rings
// keep as many points as each other.
pub(super) fn corner_steps(radii: &[f32; 4]) -> [usize; 4] {
    let largest = radii.iter().copied().fold(0.0f32, f32::max);
    let segments = ((largest.sqrt() * 1.2).ceil() as usize).clamp(1, 12);
    radii.map(|radius| if radius > 0.0 { segments } else { 0 })
}

// The outline of `rect` (x, y, width, height) with `radii` (top-left,
// top-right, bottom-right, bottom-left), moved out by `grow` (in when
// negative), clockwise from the top-left corner's start, each corner in
// its `steps`: one point where it has none.
pub(super) fn rounded_ring(
    ring: &mut Vec<Point>,
    rect: [f32; 4],
    radii: [f32; 4],
    grow: f32,
    steps: [usize; 4],
) {
    let left = rect[0] - grow;
    let top = rect[1] - grow;
    let right = (rect[0] + rect[2] + grow).max(left);
    let bottom = (rect[1] + rect[3] + grow).max(top);
    let limit = ((right - left).min(bottom - top) * 0.5).max(0.0);
    let corners = [
        ([left, top], 1.0f32, 1.0f32, std::f32::consts::PI),
        ([right, top], -1.0, 1.0, 1.5 * std::f32::consts::PI),
        ([right, bottom], -1.0, -1.0, 0.0),
        ([left, bottom], 1.0, -1.0, 0.5 * std::f32::consts::PI),
    ];
    for (corner, (at, x_in, y_in, start)) in corners.into_iter().enumerate() {
        let radius = if radii[corner] > 0.0 {
            (radii[corner] + grow).clamp(0.0, limit)
        } else {
            0.0
        };
        let center = [at[0] + x_in * radius, at[1] + y_in * radius];
        let segments = steps[corner];
        for step in 0..=segments {
            let angle = start + std::f32::consts::FRAC_PI_2 * step as f32 / segments.max(1) as f32;
            ring.push([
                center[0] + angle.cos() * radius,
                center[1] + angle.sin() * radius,
            ]);
        }
    }
}
