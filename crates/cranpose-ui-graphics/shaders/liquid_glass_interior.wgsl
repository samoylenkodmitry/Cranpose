fn glass_interior_hash(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// The glass mixes a second, wider blur of the content into its image.
override INTERIOR_PANE: bool = false;

fn glass_interior_sample(region: vec4<f32>, dims: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
    let half_texel = 0.5 / max(region.zw, vec2<f32>(1.0));
    let held = clamp(uv, half_texel, vec2<f32>(1.0) - half_texel);
    return textureSampleLevel(input_texture, input_sampler, region.xy / dims + held * (region.zw / dims), 0.0);
}

// The pane of the full program where nothing displaces it.
fn glass_interior_pane(image: vec3<f32>, dims: vec2<f32>, uv: vec2<f32>) -> vec3<f32> {
    let wide = glass_interior_sample(u[58u - u32(u[41].z > 0.5)], dims, uv).rgb;
    let amount = u[42].w;
    let normal = mix(image, wide, amount);
    let fill = select(max(normal, wide), min(normal, wide), u[24].y > 0.5);
    return mix(normal, fill, min(0.675 + 0.45 * amount, 0.9));
}

@fragment
fn glass_interior_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let region_raw = u[59];
    let dims_raw = vec2<f32>(textureDimensions(input_texture));
    let has_region = region_raw.z > 0.5 && region_raw.w > 0.5;
    let region = select(vec4<f32>(0.0, 0.0, dims_raw.x, dims_raw.y), region_raw, has_region);
    let dims = max(dims_raw, vec2<f32>(1.0));
    let coord = input.uv * u[63].xy - u[62].xy;
    let dither = (glass_interior_hash(floor(coord)) - 0.5) * (u[5].y / 255.0);
    let center_uv = clamp(input.uv, vec2<f32>(0.0), vec2<f32>(1.0));
    var src = glass_interior_sample(region, dims, center_uv);
    if INTERIOR_PANE {
        src = vec4<f32>(glass_interior_pane(src.rgb, dims, center_uv), src.a);
    }
    let tone_params = u[44];
    let luma = dot(src.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let tone = tone_params.x + luma * (tone_params.y - tone_params.x)
        - luma * luma * (1.0 - tone_params.w);
    var rgb = clamp(
        vec3<f32>(tone) + (src.rgb - vec3<f32>(luma)) * tone_params.z,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    rgb = mix(rgb, vec3<f32>(u[3].z, u[3].w, u[4].x), u[4].y);
    if u[36].w != 3.0 && u[35].z != 0.0 {
        rgb *= 1.0 - u[35].z;
    }
    let dither_weight = select(1.0, src.a, u[33].w > 0.0);
    return vec4<f32>(rgb + vec3<f32>(dither) * dither_weight, src.a) * u[63].z;
}
