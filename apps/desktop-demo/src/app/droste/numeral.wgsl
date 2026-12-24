// A digit cut into the brass plate, as dark as the hour makes it.
//
// params: 0..2 = the light on it.

fn shade(surface: ShadedSurface) -> vec4<f32> {
    let light = vec3<f32>(shaded_param(0u), shaded_param(1u), shaded_param(2u));
    return vec4<f32>(surface.color.rgb * light, surface.color.a);
}
