override HAS_DIM: bool = false;
// The wide substrate alone, blended with the sharp source.
override SHARP_AND_WIDE: bool = false;

fn get_float(index: u32) -> f32 {
    return u[index / 4u][index % 4u];
}

fn get_vec4(index: u32) -> vec4<f32> {
    return u[index / 4u];
}

// Renderer-reserved slots 236..240: the region of the input texture this
// effect reads (x, y, width, height in texels), zero when the input is the
// whole texture.
fn region_extent() -> vec4<f32> {
    let region = get_vec4(236u);
    let dims = vec2<f32>(textureDimensions(input_texture));
    if region.z > 0.5 && region.w > 0.5 {
        return region;
    }
    return vec4<f32>(0.0, 0.0, dims.x, dims.y);
}

// Renderer-reserved slots 252/253: the pixel extent the input region stands
// for when it was rasterized smaller than that (a blur's downscaled
// result); zero when the region is at its logical size.
fn logical_extent() -> vec2<f32> {
    let logical = get_vec4(252u).xy;
    if logical.x > 0.5 && logical.y > 0.5 {
        return logical;
    }
    return region_extent().zw;
}

// The region as a map from region-local uv to texture uv, computed once
// per fragment so no tap pays for a texture query or a uniform fetch.
struct RegionMap {
    offset: vec2<f32>,
    scale: vec2<f32>,
}

fn region_map() -> RegionMap {
    let region = region_extent();
    let dims = max(vec2<f32>(textureDimensions(input_texture)), vec2<f32>(1.0));
    return RegionMap(region.xy / dims, region.zw / dims);
}

fn map_uv(map: RegionMap, local_uv: vec2<f32>) -> vec2<f32> {
    return map.offset + clamp(local_uv, vec2<f32>(0.0), vec2<f32>(1.0)) * map.scale;
}

// Renderer-reserved slots 224..236: the substrate regions, the source
// blurred by the wide radius (slot 232), by half of it (228) and, for the
// Gaussian levels, by a quarter (224), packed in the same texture at their
// scratch sizes; zero when the renderer packed none. A substrate is read through its own map,
// held to its texel centers.
fn substrate_region(slot: u32) -> vec4<f32> {
    return get_vec4(slot);
}

fn has_substrate(slot: u32) -> bool {
    let region = substrate_region(slot);
    return region.z > 0.5 && region.w > 0.5;
}

fn has_substrates() -> bool {
    if (SHARP_AND_WIDE) {
        return has_substrate(232u);
    }
    return has_substrate(232u) && has_substrate(228u);
}

fn substrate_uv(slot: u32, local_uv: vec2<f32>) -> vec2<f32> {
    let region = substrate_region(slot);
    let dims = max(vec2<f32>(textureDimensions(input_texture)), vec2<f32>(1.0));
    let half_texel = 0.5 / max(region.zw, vec2<f32>(1.0));
    let held = clamp(local_uv, half_texel, vec2<f32>(1.0) - half_texel);
    return (region.xy + held * region.zw) / dims;
}

fn sd_round_rect(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// Renderer-reserved slots 240..248: the composite's rounded clip in region
// pixels (rect, then the four corner radii), zero when unclipped; slot 254:
// the composite alpha.
fn composite_coverage(local_uv: vec2<f32>) -> f32 {
    let mask_rect = get_vec4(240u);
    if mask_rect.z <= 0.5 || mask_rect.w <= 0.5 {
        return 1.0;
    }
    let radii = get_vec4(244u);
    let p = local_uv * logical_extent();
    let half_size = mask_rect.zw * 0.5;
    let center = mask_rect.xy + half_size;
    let local = p - center;
    let radius = select(
        select(radii.x, radii.y, local.x > 0.0),
        select(radii.z, radii.w, local.x > 0.0),
        local.y > 0.0,
    );
    let d = sd_round_rect(local, half_size, radius);
    return 1.0 - smoothstep(-0.5, 0.5, d);
}

const POISSON_OFFSETS: array<vec2<f32>, 36> = array<vec2<f32>, 36>(
    vec2<f32>(0.117851, 0.000000),
    vec2<f32>(-0.150515, 0.137884),
    vec2<f32>(0.023039, -0.262514),
    vec2<f32>(0.189714, 0.247449),
    vec2<f32>(-0.348149, -0.061583),
    vec2<f32>(0.329797, -0.209790),
    vec2<f32>(-0.110311, 0.410350),
    vec2<f32>(-0.210374, -0.405063),
    vec2<f32>(0.456428, 0.166687),
    vec2<f32>(-0.474837, 0.196006),
    vec2<f32>(0.228903, -0.489152),
    vec2<f32>(0.169153, 0.539288),
    vec2<f32>(-0.509831, -0.295457),
    vec2<f32>(0.598089, -0.131488),
    vec2<f32>(-0.365005, 0.519181),
    vec2<f32>(-0.084325, -0.650726),
    vec2<f32>(0.517670, 0.436293),
    vec2<f32>(-0.696621, 0.028807),
    vec2<f32>(0.508132, -0.505659),
    vec2<f32>(-0.033996, 0.735194),
    vec2<f32>(-0.483489, -0.579381),
    vec2<f32>(0.765900, 0.103051),
    vec2<f32>(-0.648945, 0.451519),
    vec2<f32>(0.177329, -0.788246),
    vec2<f32>(0.410153, 0.715772),
    vec2<f32>(-0.801810, -0.255799),
    vec2<f32>(0.778857, -0.359852),
    vec2<f32>(-0.337420, 0.806248),
    vec2<f32>(-0.301140, -0.837246),
    vec2<f32>(0.801302, 0.421142),
    vec2<f32>(-0.890044, 0.234613),
    vec2<f32>(0.505907, -0.786802),
    vec2<f32>(0.160932, 0.936418),
    vec2<f32>(-0.762677, -0.590660),
    vec2<f32>(0.975603, -0.080827),
    vec2<f32>(-0.674347, 0.728949),
);

@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    return blur_fs(input) * composite_coverage(input.uv) * get_float(254u);
}

fn dim_step(axis: f32, p0: f32, a0: f32, p1: f32, a1: f32, cur: f32) -> f32 {
    let t = clamp((axis - p0) / max(p1 - p0, 0.0001), 0.0, 1.0);
    return select(cur, mix(a0, a1, t), axis >= p0);
}

// Uniform slots 8..20 hold six (position, alpha) stops for the black dim ramp.
fn sample_dim(axis: f32) -> f32 {
    let s0 = get_vec4(8u);
    let s1 = get_vec4(12u);
    let s2 = get_vec4(16u);
    var d = s0.y;
    d = dim_step(axis, s0.x, s0.y, s0.z, s0.w, d);
    d = dim_step(axis, s0.z, s0.w, s1.x, s1.y, d);
    d = dim_step(axis, s1.x, s1.y, s1.z, s1.w, d);
    d = dim_step(axis, s1.z, s1.w, s2.x, s2.y, d);
    return dim_step(axis, s2.x, s2.y, s2.z, s2.w, d);
}

fn blur_fs(input: VertexOutput) -> vec4<f32> {
    let texture_size = logical_extent();
    let effect_rect = vec4<f32>(
        get_float(248u), get_float(249u), get_float(250u), get_float(251u)
    );
    let local = clamp(
        (input.uv * texture_size - effect_rect.xy) / max(effect_rect.zw, vec2<f32>(1.0)),
        vec2<f32>(0.0),
        vec2<f32>(1.0)
    );
    let direction = get_float(2u);
    var axis = local.x;
    if direction >= 0.5 && direction < 1.5 {
        axis = 1.0 - local.x;
    } else if direction >= 1.5 && direction < 2.5 {
        axis = local.y;
    } else if direction >= 2.5 {
        axis = 1.0 - local.y;
    }
    var color = sample_blur(input.uv, texture_size, axis);
    if (HAS_DIM) {
        let d = sample_dim(axis);
        color = vec4<f32>(color.rgb * (1.0 - d), color.a + d * (1.0 - color.a));
    }
    return color;
}

fn sample_blur(input_uv: vec2<f32>, texture_size: vec2<f32>, axis: f32) -> vec4<f32> {
    let map = region_map();

    // Smoothstep avoids a derivative discontinuity where the frosted region
    // meets the sharp scene. The radius itself—not output alpha—varies.
    let progress = smoothstep(get_float(3u), get_float(4u), axis);
    let radius_px = mix(get_float(0u), get_float(1u), progress);
    let region_raw = get_vec4(236u);
    let target_blended = region_raw.z <= 0.5 && region_raw.w <= 0.5 && has_substrates();
    if radius_px < 0.25 {
        if target_blended {
            return vec4<f32>(0.0);
        }
        return textureSampleLevel(input_texture, input_sampler, map_uv(map, input_uv), 0.0);
    }

    // With the renderer's substrates the radius at this fragment is
    // realised by the two levels of the ladder around it, the sharp source
    // and the blurs halving from the wide radius, blended by where the
    // radius falls between them. Without the quarter level the sharp
    // source blends with the half level directly.
    if (has_substrates()) {
        let wide_radius = max(get_float(0u), get_float(1u));
        if (SHARP_AND_WIDE) {
            let share = clamp(radius_px / wide_radius, 0.0, 1.0);
            let wide = textureSampleLevel(input_texture, input_sampler, substrate_uv(232u, input_uv), 0.0);
            if (target_blended) {
                return wide * share;
            }
            return mix(textureSampleLevel(input_texture, input_sampler, map_uv(map, input_uv), 0.0), wide, share);
        }
        let half_radius = wide_radius * 0.5;
        let quarter = has_substrate(224u);
        let quarter_radius = select(0.0, wide_radius * 0.25, quarter);
        var low_uv: vec2<f32>;
        var high_uv: vec2<f32>;
        var fraction: f32;
        var low_from_target = false;
        if (quarter & (radius_px <= quarter_radius)) {
            low_uv = map_uv(map, input_uv);
            high_uv = substrate_uv(224u, input_uv);
            fraction = radius_px / max(quarter_radius, 0.001);
            low_from_target = target_blended;
        } else if (radius_px <= half_radius) {
            let span = max(half_radius - quarter_radius, 0.001);
            low_uv = select(map_uv(map, input_uv), substrate_uv(224u, input_uv), quarter);
            high_uv = substrate_uv(228u, input_uv);
            fraction = (radius_px - quarter_radius) / span;
            low_from_target = target_blended & !quarter;
        } else {
            let span = max(wide_radius - half_radius, 0.001);
            low_uv = substrate_uv(228u, input_uv);
            high_uv = substrate_uv(232u, input_uv);
            fraction = clamp((radius_px - half_radius) / span, 0.0, 1.0);
        }
        let high = textureSampleLevel(input_texture, input_sampler, high_uv, 0.0);
        if (low_from_target) {
            return high * fraction;
        }
        let low = textureSampleLevel(input_texture, input_sampler, low_uv, 0.0);
        return mix(low, high, fraction);
    }

    // Without substrates, a stable Vogel-disk kernel avoids the separated
    // echo copies produced by a sparse Cartesian grid at large radii. Radial
    // weights approximate a Gaussian while 37 taps keep the full-screen-bar
    // pass mobile-friendly.
    let texel = vec2<f32>(radius_px) / max(texture_size, vec2<f32>(1.0));
    var color = textureSampleLevel(input_texture, input_sampler, map_uv(map, input_uv), 0.0) * 1.5;
    var total_weight = 1.5;
    for (var i: u32 = 0u; i < 36u; i = i + 1u) {
        let offset = POISSON_OFFSETS[i];
        let radius_squared = dot(offset, offset);
        let weight = 1.25 - 0.75 * radius_squared;
        let sample_uv = clamp(
            input_uv + offset * texel,
            vec2<f32>(0.0),
            vec2<f32>(1.0)
        );
        color = color + textureSampleLevel(input_texture, input_sampler, map_uv(map, sample_uv), 0.0) * weight;
        total_weight = total_weight + weight;
    }
    return color / max(total_weight, 0.00001);
}
