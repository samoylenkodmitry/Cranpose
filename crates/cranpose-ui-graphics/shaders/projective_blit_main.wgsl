

@vertex
fn projective_blit_vs(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    let x = (input.position.x / blit.viewport.x) * 2.0 - 1.0;
    let y = 1.0 - (input.position.y / blit.viewport.y) * 2.0;
    output.clip_position = vec4<f32>(x, y, blit.depth.x, 1.0);
    return output;
}

fn projective_texel(origin: vec2<i32>, texel: vec2<i32>, last: vec2<i32>) -> vec4<f32> {
    return textureLoad(input_texture, origin + clamp(texel, vec2<i32>(0), last), 0);
}

// Bilinear over the surface's own texels, weighted by the position within
// the surface: a surface that shares a texture composites exactly as one
// in a texture of its own, and a tap at its edge reads its own texels as
// clamp-to-edge would.
fn projective_texels(source_pos: vec2<f32>, origin: vec2<i32>, extent: vec2<f32>) -> vec4<f32> {
    let last = vec2<i32>(extent) - vec2<i32>(1);
    let texel_pos = clamp(source_pos, vec2<f32>(0.5), extent - vec2<f32>(0.5)) - vec2<f32>(0.5);
    let base = floor(texel_pos);
    let weight = texel_pos - base;
    let cell = vec2<i32>(base);
    let top = mix(
        projective_texel(origin, cell, last),
        projective_texel(origin, cell + vec2<i32>(1, 0), last),
        weight.x,
    );
    let bottom = mix(
        projective_texel(origin, cell + vec2<i32>(0, 1), last),
        projective_texel(origin, cell + vec2<i32>(1, 1), last),
        weight.x,
    );
    return mix(top, bottom, weight.y);
}

// The share of a pixel of the target that the rounded clip lets through where
// the pixel shows `source_pos`. `across` and `down` are the steps of the
// surface that one pixel of the target takes to the right and down, so an edge
// blends over one pixel of the target however the surface lies on it.
fn projective_clip(source_pos: vec2<f32>, across: vec2<f32>, down: vec2<f32>) -> f32 {
    let half_size = 0.5 * blit.mask_rect.zw;
    let p = source_pos - blit.mask_rect.xy - half_size;
    let radii = select(blit.mask_radii.xz, blit.mask_radii.yw, p.x > 0.0);
    let radius = select(radii.x, radii.y, p.y > 0.0);
    let q = abs(p) - half_size + radius;
    let past = max(q, vec2<f32>(0.0));
    let reach = length(past);
    let straight = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let outward = sign(p) * select(straight, past / max(reach, 0.00001), reach > 0.0);
    let distance = reach + min(max(q.x, q.y), 0.0) - radius;
    let step = length(vec2<f32>(dot(outward, across), dot(outward, down)));
    return clamp(0.5 - distance / max(step, 0.00001), 0.0, 1.0);
}

@fragment
fn projective_blit_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let p = vec3<f32>(input.clip_position.xy, 1.0);
    let denom = dot(blit.inverse_row2.xyz, p);
    if (abs(denom) <= 0.00001) {
        discard;
    }

    let source_x = dot(blit.inverse_row0.xyz, p) / denom;
    let source_y = dot(blit.inverse_row1.xyz, p) / denom;
    let at = vec2<f32>(source_x, source_y);
    var source_pos = at;
    var share = blit.alpha.x;
    if (PROJECTIVE_ROUNDED) {
        // The clip cuts the pixels past the surface too. Those along a straight
        // edge show the last texels that the layer covers whole: the content
        // leaves a part of the texel in which the layer ends clear.
        source_pos = clamp(
            at,
            ceil(blit.mask_rect.xy - 0.02) + 0.5,
            floor(blit.mask_rect.xy + blit.mask_rect.zw + 0.02) - 0.5,
        );
        let across = vec2<f32>(blit.inverse_row0.x, blit.inverse_row1.x) - at * blit.inverse_row2.x;
        let down = vec2<f32>(blit.inverse_row0.y, blit.inverse_row1.y) - at * blit.inverse_row2.y;
        share *= projective_clip(at, across / denom, down / denom);
        if (share <= 0.0) {
            discard;
        }
    }
    if (PROJECTIVE_TEXELS) {
        let in_region = blit.source_region.z > 0.0 && blit.source_region.w > 0.0;
        let extent = select(blit.source_size, blit.source_region.zw, in_region);
        if (!PROJECTIVE_ROUNDED) {
            if (source_x < 0.0 || source_y < 0.0 || source_x > extent.x || source_y > extent.y) {
                discard;
            }
        }
        let origin = vec2<i32>(select(vec2<f32>(0.0), blit.source_region.xy, in_region));
        return projective_texels(source_pos, origin, extent) * share;
    }
    if (!PROJECTIVE_ROUNDED) {
        if (source_x < 0.0 || source_y < 0.0 || source_x > blit.source_size.x || source_y > blit.source_size.y) {
            discard;
        }
    }

    return composite_sample(source_pos, blit.source_size, blit.sampling.x) * share;
}
