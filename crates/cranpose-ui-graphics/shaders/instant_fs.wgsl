// Mode values: 0 = straight premultiplied; 1 = mask premultiplied;
// 2 = sampled unscaled; 3 = solid vertex colour; 4 = mask unscaled.
@group(2) @binding(0)
var<uniform> instant_texels: vec4<u32>;

@fragment
fn instant_fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let mode = instant_texels.x;
    let uv = clamp(input.uv, input.uv_bounds.xy, input.uv_bounds.zw);
    let sampled = textureSampleLevel(image_texture, image_sampler, uv, 0.0);
    var texel = select(sampled, vec4<f32>(1.0, 1.0, 1.0, sampled.r), (mode == 1u) | (mode == 4u));
    texel = select(texel, vec4<f32>(1.0), mode == 3u);
    let color = texel * input.color;
    return vec4<f32>(color.rgb * select(color.a, 1.0, (mode == 2u) | (mode == 4u)), color.a);
}
