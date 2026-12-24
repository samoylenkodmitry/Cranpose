// The wall in the light of its hour. The content holds the wall and, in its
// frame, the wall again step by step smaller, so a copy that shows small
// reads the size that fits its pixels.
//
// params beside the light's: 30 = the focus's place down the content.

const STEP: f32 = 2.2;

fn nested(uv: vec2<f32>, level: f32) -> vec3<f32> {
    let focus = vec2<f32>(0.5, shaded_param(30u));
    return content_color(focus + (uv - focus) * pow(STEP, -level)).rgb;
}

fn shade(surface: ShadedSurface) -> vec4<f32> {
    let uv = surface.uv;
    let texel = uv * mesh.source_region.zw;
    let size = steps_smaller(max(length(dpdx(texel)), length(dpdy(texel))));
    var paint = surface.color.rgb;
    if (size > 0.02) {
        let level = floor(size);
        paint = mix(nested(uv, level), nested(uv, level + 1.0), size - level);
    }
    return vec4<f32>(in_light(paint, uv, surface.normal, size), 1.0) * surface.color.a;
}
