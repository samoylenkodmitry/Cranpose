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
    // zw = the scene's floored top-left origin in target pixels, so noise keys
    // to scene-local pixels across scroll.
    shadow: vec4<f32>,
    // xy = how wide a penumbra is, in shadow map coordinates along each
    // axis, a unit of shadow map depth behind its caster; zw = the full-res
    // pixel offset of the half-resolution shadow mask from the target origin
    // (0 or -1 per axis, locking mask texels to scene-local 2x2 blocks).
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
@group(2) @binding(4) var shadow_mask: texture_2d<f32>;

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
    let dpos_dx = dpdxFine(position);
    let dpos_dy = dpdyFine(position);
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

// The share of a soft light (size > 0) that reaches `position` in the shadow
// map, seen at the screen pixel `pixel`: first finds how far the casters
// around the point lie in front of the receiver's plane, then filters over
// the penumbra that distance opens, with more taps for a wider penumbra.
// Returns (visibility, clamped penumbra width in [0, 1] over 32 shadow texels).
fn shadow_visibility_soft_pair(
    position: vec3<f32>,
    pixel: vec2<f32>,
    depth_slope: vec2<f32>,
) -> vec2<f32> {
    let uv = vec2<f32>(position.x * 0.5 + 0.5, 0.5 - position.y * 0.5);
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec2<f32>(1.0, 1.0);
    }
    let depth = clamp(position.z, 0.0, 1.0) - mesh.shadow.y;
    let turn = tap_turn(pixel);
    let base_dir = vec2<f32>(cos(turn), sin(turn));
    let search = mesh.shadow_soft.xy * depth;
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
        return vec2<f32>(1.0, 1.0);
    }
    let penumbra = max(mesh.shadow_soft.xy * (blocker_gap / blockers), vec2<f32>(mesh.shadow.x));
    let texels = max(penumbra.x, penumbra.y) / mesh.shadow.x;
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
    return vec2<f32>(lit * inv_count, clamp(texels * (1.0 / 32.0), 0.0, 1.0));
}

fn shadow_visibility_soft(position: vec3<f32>, pixel: vec2<f32>, depth_slope: vec2<f32>) -> f32 {
    return shadow_visibility_soft_pair(position, pixel - mesh.shadow.zw, depth_slope).x;
}

// Unwrapped normalized log-depth in [0.01, 1.0]; 0.0 is reserved for cleared mask texels.
fn mask_log_depth(clip_z: f32) -> f32 {
    let norm = clamp((log2(max(1.0 - clip_z, 9.536743e-7)) + 20.0) * (1.0 / 20.0), 0.0, 1.0);
    return 0.01 + norm * 0.99;
}

fn unpack_mask_depth(gb: vec2<f32>) -> f32 {
    return gb.x * (255.0 * 256.0 / 65535.0) + gb.y * (255.0 / 65535.0);
}

// Reads the four half-resolution soft-shadow mask texels around `pixel`,
// checking unwrapped log-depth on every tap; refines to full-resolution PCSS
// where any tap's depth disagrees, a tight contact narrows, or near full umbra.
fn shadow_visibility_half(
    light_position: vec3<f32>,
    pixel: vec2<f32>,
    clip_z: f32,
    depth_slope: vec2<f32>,
) -> f32 {
    let mask_dims = vec2<i32>(textureDimensions(shadow_mask));
    let tc = (pixel - mesh.shadow_soft.zw) * 0.5 - vec2<f32>(0.5);
    let p0 = vec2<i32>(floor(tc));
    let f = tc - vec2<f32>(p0);
    let lim = mask_dims - vec2<i32>(1);
    let z = mask_log_depth(clip_z);
    var v = 0.0;
    var bad = false;
    for (var i = 0; i < 4; i += 1) {
        let dx = i & 1;
        let dy = i >> 1;
        let wx = select(1.0 - f.x, f.x, dx == 1);
        let wy = select(1.0 - f.y, f.y, dy == 1);
        let t = textureLoad(shadow_mask, clamp(p0 + vec2<i32>(dx, dy), vec2<i32>(0), lim), 0);
        bad = bad | (abs(unpack_mask_depth(t.gb) - z) > 0.00018) | (t.a > 0.02);
        v += t.r * (wx * wy);
    }
    if (bad | ((v > 0.002) & (v < 0.06))) {
        return shadow_visibility_soft(light_position, pixel, depth_slope);
    }
    return v;
}
