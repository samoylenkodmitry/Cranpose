@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let source = textureSampleLevel(input_texture, input_sampler, region_uv(input.uv), 0.0);
    let position = input.uv * u[0].xy;
    let rgb = source.rgb / max(source.a, 0.0001);
    let lit = floating_contact_light(rgb, length(position - u[0].zw), u[1].y, u[1].x, 1.0);
    return vec4<f32>(lit * source.a, source.a) * composite_factor(input.uv);
}
