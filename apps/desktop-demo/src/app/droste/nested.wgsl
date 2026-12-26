// The wall with the picture in its frame: the wall itself, a step smaller
// about its focus, and in that picture's frame the wall again, six times.
// Each is read from the whole wall over all the texels a pixel covers.
//
// params: 0, 1 = the focus; 2..5 = the picture's left, top, right and
// bottom, all from 0 to 1 over the wall.

const STEP_LOG2: f32 = 1.1375035;

fn in_picture(p: vec2<f32>) -> bool {
    let first = u[0].zw;
    let last = u[1].xy;
    return p.x > first.x && p.y > first.y && p.x < last.x && p.y < last.y;
}

@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let texels = vec2<f32>(textureDimensions(input_texture));
    let wall = u[62];
    var p = (input.uv * texels - wall.xy) / wall.zw;
    if (!in_picture(p)) {
        return textureSampleLevel(input_texture, input_sampler, input.uv, 0.0);
    }
    // The picture's edges seen from the focus say how many steps the point
    // goes out before it leaves the picture.
    let focus = u[0].xy;
    let from_focus = p - focus;
    let edge = select(u[0].zw, u[1].xy, from_focus > vec2<f32>(0.0)) - focus;
    let out = abs(edge) / max(abs(from_focus), vec2<f32>(1.0e-6));
    let steps = max(ceil(log2(min(out.x, out.y)) / STEP_LOG2), 1.0);
    if (!(steps <= 6.0)) {
        return vec4<f32>(0.93, 0.91, 0.86, 1.0);
    }
    let size = exp2(steps * STEP_LOG2);
    p = focus + from_focus * size;
    // Reads halfway between texels take four at once.
    let count = min(i32(ceil(size * 0.5 + 0.5)), 32);
    let spread = size / f32(count);
    let first = p * wall.zw - vec2<f32>(0.5 * size - 0.5 * spread);
    var sum = vec4<f32>(0.0);
    for (var row = 0; row < count; row = row + 1) {
        for (var column = 0; column < count; column = column + 1) {
            let at = clamp(
                first + vec2<f32>(f32(column), f32(row)) * spread,
                vec2<f32>(0.5),
                wall.zw - vec2<f32>(0.5),
            );
            sum += textureSampleLevel(input_texture, input_sampler, (at + wall.xy) / texels, 0.0);
        }
    }
    return sum / max(sum.a, 1.0e-3);
}
