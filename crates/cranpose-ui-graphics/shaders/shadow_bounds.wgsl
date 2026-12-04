// Reduces the soft-shadow depth map into a 256x256 min/max mip chain in
// Rgba8Unorm (xy = conservative floor 16-bit min, zw = conservative ceil
// 16-bit max) detrended against the scene's screen-parallel depth slope
// so oblique directional lights still allow tight early-out bounds.
// It follows `fullscreen_quad_vs.wgsl`.

struct ShadowBoundsUniforms {
    // xy = screen-parallel shadow depth slope (a, b) = (dz/du, dz/dv);
    // z = offset = max(a, 0) + max(b, 0);
    // w = inv_scale = 1 / (1 + |a| + |b|).
    plane: vec4<f32>,
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
@group(1) @binding(0) var<uniform> bounds: ShadowBoundsUniforms;

fn pack_bounds_q(lo: f32, hi: f32) -> vec4<f32> {
    let lo_hi = floor(lo * (1.0 / 256.0));
    let lo_lo = lo - lo_hi * 256.0;
    let hi_hi = floor(hi * (1.0 / 256.0));
    let hi_lo = hi - hi_hi * 256.0;
    return vec4<f32>(lo_hi, lo_lo, hi_hi, hi_lo) * (1.0 / 255.0);
}

fn unpack_bounds_q(pair: vec2<f32>) -> f32 {
    return floor(pair.x * 255.0 + 0.5) * 256.0 + floor(pair.y * 255.0 + 0.5);
}

@fragment
fn shadow_bounds_first_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source_texture));
    let slope = bounds.plane.xy;
    let offset = bounds.plane.z;
    let inv_scale = bounds.plane.w;
    var min_norm = 1.0;
    var max_norm = 0.0;
    for (var dy = 0; dy < 4; dy++) {
        for (var dx = 0; dx < 4; dx++) {
            let sample_uv = input.uv + vec2<f32>(f32(dx) - 1.5, f32(dy) - 1.5) * texel;
            let depth = textureSampleLevel(source_texture, source_sampler, sample_uv, 0.0).r;
            let norm = (depth - dot(slope, sample_uv) + offset) * inv_scale;
            min_norm = min(min_norm, norm);
            max_norm = max(max_norm, norm);
        }
    }
    let lo = floor(clamp(min_norm, 0.0, 1.0) * 65535.0);
    let hi = ceil(clamp(max_norm, 0.0, 1.0) * 65535.0);
    return pack_bounds_q(lo, hi);
}

@fragment
fn shadow_bounds_mip_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let half_texel = 0.5 / vec2<f32>(textureDimensions(source_texture));
    let t0 = textureSampleLevel(
        source_texture,
        source_sampler,
        input.uv + vec2<f32>(-half_texel.x, -half_texel.y),
        0.0,
    );
    let t1 = textureSampleLevel(
        source_texture,
        source_sampler,
        input.uv + vec2<f32>(half_texel.x, -half_texel.y),
        0.0,
    );
    let t2 = textureSampleLevel(
        source_texture,
        source_sampler,
        input.uv + vec2<f32>(-half_texel.x, half_texel.y),
        0.0,
    );
    let t3 = textureSampleLevel(
        source_texture,
        source_sampler,
        input.uv + vec2<f32>(half_texel.x, half_texel.y),
        0.0,
    );
    let lo = min(
        min(unpack_bounds_q(t0.xy), unpack_bounds_q(t1.xy)),
        min(unpack_bounds_q(t2.xy), unpack_bounds_q(t3.xy)),
    );
    let hi = max(
        max(unpack_bounds_q(t0.zw), unpack_bounds_q(t1.zw)),
        max(unpack_bounds_q(t2.zw), unpack_bounds_q(t3.zw)),
    );
    return pack_bounds_q(lo, hi);
}
