// The part of a mesh surface's shader that every surface pipeline shares:
// the mesh's uniforms and vertex, its content, the shadow map and the cut
// a portal's window makes. `mesh_surface.wgsl` and the prelude of an app's
// surface shader (`mesh_shaded.wgsl`) each follow it.

struct MeshUniforms {
    clip_from_model: mat4x4<f32>,
    scene_from_model: mat4x4<f32>,
    // Maps the mesh into the shadow map: x and y from -1 to 1, depth from 0
    // nearest the light to 1.
    light_clip_from_model: mat4x4<f32>,
    // Maps the scene into the page's clip space, for glass's bent rays.
    clip_from_scene: mat4x4<f32>,
    // Rows of the inverse transpose of the model matrix's 3x3: turns model
    // normals into scene space.
    normal_x: vec4<f32>,
    normal_y: vec4<f32>,
    normal_z: vec4<f32>,
    // xyz = the eye in scene space.
    eye: vec4<f32>,
    // xyz = the direction the light travels, of length one; w = the ambient
    // share, or below zero for a scene without light.
    light: vec4<f32>,
    // xy = the texel where the content starts; zw = its size in texels.
    source_region: vec4<f32>,
    // x = the surface's alpha; y = 1 for a lit surface, 0 for an unlit one,
    // 2 for one that emits its colour, which neither light nor shadow
    // changes; z = 1 for a sheet whose outline is its texture's edge.
    params: vec4<f32>,
    // x = one shadow map texel in texture coordinates; y = the depth bias;
    // zw = screen-parallel shadow depth slope (dz/du, dz/dv) used to detrend
    // the soft-shadow min/max depth mip chain.
    shadow: vec4<f32>,
    // xy = how wide a penumbra is, in shadow map coordinates along each
    // axis, a unit of shadow map depth behind its caster; z > 0 for a light
    // of some size, whose shadows soften away from their casters.
    shadow_soft: vec4<f32>,
    // x = one over the glass's refractive index; y = how far a ray travels
    // inside it, in scene units; zw = the page's size in pixels.
    glass: vec4<f32>,
    // rgb = the colour the glass tints what shows through it.
    glass_tint: vec4<f32>,
    // xy = the page pixel the backdrop copy starts at; zw = its size.
    backdrop_region: vec4<f32>,
    // For a surface in a portal's space, the window's plane: a scene point
    // p lies beyond it where dot(xyz, p) + w >= 0.
    clip: vec4<f32>,
}

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
}

@group(0) @binding(0) var input_texture: texture_2d<f32>;
@group(0) @binding(1) var input_sampler: sampler;
@group(1) @binding(0) var<uniform> mesh: MeshUniforms;
@group(2) @binding(0) var shadow_map: texture_depth_2d;
@group(2) @binding(1) var shadow_sampler: sampler_comparison;
// The shadow map again, read as the depth of the nearest texel: GLSL
// samples a texture with one sampler, and reads a depth texture's depth
// only through a plain float sampler, which `texture_depth_2d` with a
// plain sampler is not.
@group(2) @binding(2) var shadow_depth: texture_2d<f32>;
@group(2) @binding(3) var shadow_depth_sampler: sampler;
// Conservative detrended min/max shadow depth mip chain (256x256 down to 1x1,
// xy = 16-bit floor min, zw = 16-bit ceil max), built only for soft shadows.
@group(2) @binding(4) var shadow_bounds: texture_2d<f32>;

// The content's colour at `uv`, read half a texel in from its edge so a
// surface that shares its texture never filters in a neighbour's texels.
// The content has one level of detail, read explicitly, so a shader may
// read it inside a branch too.
fn content_color(uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(input_texture));
    let first = mesh.source_region.xy + vec2<f32>(0.5);
    let last = mesh.source_region.xy + mesh.source_region.zw - vec2<f32>(0.5);
    let texel = clamp(mesh.source_region.xy + uv * mesh.source_region.zw, first, last);
    return textureSampleLevel(input_texture, input_sampler, texel / size, 0.0);
}

// How much of the pixel at `uv` the surface covers: all of it, except along
// the outline of a sheet whose outline is its texture's edge, where it is
// the pixel's distance inside the edge, so the outline fades over a pixel
// at any angle instead of stepping from pixel to pixel.
fn outline_coverage(uv: vec2<f32>) -> f32 {
    let pixel = fwidth(uv);
    if (mesh.params.z < 0.5) {
        return 1.0;
    }
    let inside = min(uv, vec2<f32>(1.0) - uv) / max(pixel, vec2<f32>(1.0e-6));
    return clamp(min(inside.x, inside.y), 0.0, 1.0);
}

// Whether a point of a surface in a portal's space lies on the near side of
// its window's plane, where the space does not show.
fn before_window(position: vec3<f32>) -> bool {
    return dot(mesh.clip.xyz, position) + mesh.clip.w < 0.0;
}

// Cosine and sine of the golden angle (2.399963 rad), so soft shadow taps
// step around the unit disc by 2D rotation instead of calling cos/sin per tap.
const GOLDEN_COS: f32 = -0.73736888;
const GOLDEN_SIN: f32 = 0.67549029;

// How far the taps turn at the screen pixel `pixel`: interleaved gradient
// noise. One pattern for every pixel would draw each tap as a copy of the
// shadow's edge; turned from pixel to pixel, the taps fill the penumbra
// evenly.
fn tap_turn(pixel: vec2<f32>) -> f32 {
    let noise = fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715))));
    return noise * 6.2831853;
}

// The share of a hard light (size zero) that reaches `position` in the shadow
// map: four taps around the point.
fn shadow_visibility_hard(position: vec3<f32>) -> f32 {
    let uv = vec2<f32>(position.x * 0.5 + 0.5, 0.5 - position.y * 0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return 1.0;
    }
    let depth = clamp(position.z, 0.0, 1.0) - mesh.shadow.y;
    let step = mesh.shadow.x * 0.5;
    var lit = textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-step, -step), depth);
    lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(step, -step), depth);
    lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-step, step), depth);
    lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(step, step), depth);
    return lit * 0.25;
}

// Shadow-map depth slope (dz/du, dz/dv) across the receiver triangle, computed
// from screen-space derivatives in uniform control flow so distant PCSS taps
// compare against the receiver's own plane instead of its centre depth.
fn receiver_plane_depth_bias(position: vec3<f32>) -> vec2<f32> {
    let dpos_dx = dpdx(position);
    let dpos_dy = dpdy(position);
    let det = dpos_dx.x * dpos_dy.y - dpos_dx.y * dpos_dy.x;
    if (abs(det) <= 1.0e-10) {
        return vec2<f32>(0.0);
    }
    let scale = 2.0 / det;
    return vec2<f32>(
        (dpos_dy.y * dpos_dx.z - dpos_dx.y * dpos_dy.z) * scale,
        (dpos_dy.x * dpos_dx.z - dpos_dx.x * dpos_dy.z) * scale,
    );
}

fn unpack_bounds_16(pair: vec2<f32>) -> f32 {
    return (pair.x * 65280.0 + pair.y * 255.0) * (1.0 / 65535.0);
}

fn shadow_bounds_mip(lo: vec2<f32>, hi: vec2<f32>) -> f32 {
    let span = max(hi.x - lo.x, hi.y - lo.y);
    return clamp(ceil(log2(max(span * 256.0 * 1.004, 1.0))), 0.0, 8.0);
}

fn shadow_bounds_min(lo: vec2<f32>, hi: vec2<f32>) -> f32 {
    let mip = shadow_bounds_mip(lo, hi);
    let c0 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, lo, mip).xy;
    let c1 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, vec2<f32>(hi.x, lo.y), mip).xy;
    let c2 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, vec2<f32>(lo.x, hi.y), mip).xy;
    let c3 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, hi, mip).xy;
    return min(
        min(unpack_bounds_16(c0), unpack_bounds_16(c1)),
        min(unpack_bounds_16(c2), unpack_bounds_16(c3)),
    );
}

fn shadow_bounds_max(lo: vec2<f32>, hi: vec2<f32>) -> f32 {
    let mip = shadow_bounds_mip(lo, hi);
    let c0 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, lo, mip).zw;
    let c1 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, vec2<f32>(hi.x, lo.y), mip).zw;
    let c2 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, vec2<f32>(lo.x, hi.y), mip).zw;
    let c3 = textureSampleLevel(shadow_bounds, shadow_depth_sampler, hi, mip).zw;
    return max(
        max(unpack_bounds_16(c0), unpack_bounds_16(c1)),
        max(unpack_bounds_16(c2), unpack_bounds_16(c3)),
    );
}

// The share of a soft light (size > 0) that reaches `position` in the shadow
// map, seen at the screen pixel `pixel`: first finds how far the casters
// around the point lie in front of the receiver's plane, then filters over
// the penumbra that distance opens, with more taps for a wider penumbra.
fn shadow_visibility_soft(position: vec3<f32>, pixel: vec2<f32>, depth_slope: vec2<f32>) -> f32 {
    let uv = vec2<f32>(position.x * 0.5 + 0.5, 0.5 - position.y * 0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return 1.0;
    }
    let depth = clamp(position.z, 0.0, 1.0) - mesh.shadow.y;
    if (depth <= 0.0) {
        return 1.0;
    }
    let texel = mesh.shadow.x;
    let search = mesh.shadow_soft.xy * depth;
    let plane_slope = mesh.shadow.zw;
    let abs_plane = abs(plane_slope);
    let bounds_offset = max(plane_slope.x, 0.0) + max(plane_slope.y, 0.0);
    let bounds_scale = 1.0 + abs_plane.x + abs_plane.y;
    let d_here = depth - dot(plane_slope, uv);
    let rel_slope = abs(depth_slope - plane_slope);
    let search_lo = clamp(uv - search - vec2<f32>(texel), vec2<f32>(0.0), vec2<f32>(1.0));
    let search_hi = clamp(uv + search + vec2<f32>(texel), vec2<f32>(0.0), vec2<f32>(1.0));
    let search_span = max(uv - search_lo, search_hi - uv);
    let lit_margin = min(dot(rel_slope, search_span), dot(abs_plane, search_span))
        + (abs_plane.x + abs_plane.y) * (0.5 * texel)
        + 1.0e-5;
    let min_d = shadow_bounds_min(search_lo, search_hi) * bounds_scale - bounds_offset;
    if (min_d >= d_here + lit_margin) {
        return 1.0;
    }
    let turn = tap_turn(pixel);
    let base_dir = vec2<f32>(cos(turn), sin(turn));
    var blockers = 0.0;
    var blocker_gap = 0.0;
    var dir = base_dir;
    for (var index = 0u; index < 16u; index++) {
        // Quadratic radius starts at the pixel itself (r = 0) and concentrates
        // early taps near `uv` so small close casters (like lifted stamp edges)
        // never slip between coarse outer rings of a wide search disk.
        let t = f32(index) * (1.0 / 15.0);
        let tap_uv = clamp(uv + ((t * t) * dir) * search, vec2<f32>(0.0), vec2<f32>(1.0));
        let found = textureSampleLevel(shadow_depth, shadow_depth_sampler, tap_uv, 0.0).r;
        // Only offset uphill toward the light (`dot < 0`): positive slope
        // extrapolation on a convex mesh (like a curled stamp edge) pushes
        // receiver_depth behind surfaces that actually lie behind it.
        let receiver_depth = depth + min(dot(depth_slope, tap_uv - uv), 0.0);
        if (found < receiver_depth) {
            blockers += 1.0;
            blocker_gap += receiver_depth - found;
        }
        dir = vec2<f32>(
            dir.x * GOLDEN_COS - dir.y * GOLDEN_SIN,
            dir.x * GOLDEN_SIN + dir.y * GOLDEN_COS,
        );
    }
    if (blockers == 0.0) {
        return 1.0;
    }
    let penumbra = max(mesh.shadow_soft.xy * (blocker_gap / blockers), vec2<f32>(texel));
    let pcf_lo = clamp(uv - penumbra - vec2<f32>(texel), vec2<f32>(0.0), vec2<f32>(1.0));
    let pcf_hi = clamp(uv + penumbra + vec2<f32>(texel), vec2<f32>(0.0), vec2<f32>(1.0));
    let pcf_span = max(uv - pcf_lo, pcf_hi - uv);
    let umbra_margin = max(dot(rel_slope, pcf_span), dot(abs_plane, pcf_span))
        + (abs_plane.x + abs_plane.y) * texel
        + 1.0e-5;
    let max_d = shadow_bounds_max(pcf_lo, pcf_hi) * bounds_scale - bounds_offset;
    if (max_d < d_here - umbra_margin) {
        return 0.0;
    }
    let texels = max(penumbra.x, penumbra.y) / texel;
    let count = u32(clamp(texels, 16.0, 32.0));
    let inv_count = 1.0 / f32(count);
    var lit = 0.0;
    dir = base_dir;
    var r_sq = 0.5 * inv_count;
    for (var index = 0u; index < count; index++) {
        let tap_uv = clamp(uv + (sqrt(r_sq) * dir) * penumbra, vec2<f32>(0.0), vec2<f32>(1.0));
        let tap_depth = max(depth + min(dot(depth_slope, tap_uv - uv), 0.0), 0.0);
        lit += textureSampleCompareLevel(shadow_map, shadow_sampler, tap_uv, tap_depth);
        dir = vec2<f32>(
            dir.x * GOLDEN_COS - dir.y * GOLDEN_SIN,
            dir.x * GOLDEN_SIN + dir.y * GOLDEN_COS,
        );
        r_sq += inv_count;
    }
    return lit * inv_count;
}
