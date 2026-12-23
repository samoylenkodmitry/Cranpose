// A slab in the light of the wall it hangs on. Its content holds one size of
// it, so a copy that shows small reads all the texels its pixels cover.
//
// params beside the light's: 15, 23 = where the slab starts on the wall;
// 30, 31 = how much of the wall it covers, both in shares of the wall.

// The most reads a pixel takes across.
const MOST_READS: f32 = 8.0;

fn shade(surface: ShadedSurface) -> vec4<f32> {
    let uv = surface.uv;
    let across = dpdx(uv);
    let down = dpdy(uv);
    let texels = mesh.source_region.zw;
    let covered = max(length(across * texels), length(down * texels));
    var paint = surface.color.rgb;
    let reads = clamp(ceil(0.75 * covered), 1.0, MOST_READS);
    if (reads > 1.0) {
        paint = vec3<f32>(0.0);
        for (var row = 0.5; row < reads; row += 1.0) {
            for (var column = 0.5; column < reads; column += 1.0) {
                let at = vec2<f32>(column, row) / reads - 0.5;
                paint += content_color(uv + at.x * across + at.y * down).rgb;
            }
        }
        paint = paint / (reads * reads);
    }
    let start = vec2<f32>(shaded_param(15u), shaded_param(23u));
    let share = vec2<f32>(shaded_param(30u), shaded_param(31u));
    let lit = in_light(paint, start + uv * share, surface.normal, steps_smaller(covered));
    return vec4<f32>(lit, 1.0) * surface.color.a;
}
