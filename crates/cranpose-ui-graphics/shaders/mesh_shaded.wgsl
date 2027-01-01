// The part of a shaded surface's shader the framework writes, after
// `mesh_common.wgsl`: a mesh in a 3D scene whose pixels each ask the app's
// `shade` function for their colour. The app's WGSL follows this and
// defines
//
//     fn shade(surface: ShadedSurface) -> vec4<f32>
//
// which returns the colour, premultiplied, from what `ShadedSurface` holds
// in the mesh's own coordinates. It reads its values with
// `shaded_param(index)`.

struct ShadedUniforms {
    // xyz = the eye in the mesh's coordinates.
    eye: vec4<f32>,
    // xyz = the direction the light travels in the mesh's coordinates, of
    // length one; w = its ambient share, below zero for a scene without
    // light.
    light: vec4<f32>,
    params: array<vec4<f32>, 8>,
}

// A point of the surface, in the mesh's own coordinates.
struct ShadedSurface {
    // The content's colour there, premultiplied.
    color: vec4<f32>,
    // Where the point lies in the content: (0, 0) at its top left corner,
    // (1, 1) at its bottom right. `content_color` reads the content at any
    // such point.
    uv: vec2<f32>,
    position: vec3<f32>,
    // The eye.
    eye: vec3<f32>,
    // Of length one, on the side the eye sees.
    normal: vec3<f32>,
    // Toward the eye, of length one.
    to_eye: vec3<f32>,
    // Toward the light, of length one; zero without a light.
    to_light: vec3<f32>,
    // How much of the light reaches the point: 0 in full shadow, 1 lit.
    lit: f32,
    // How bright a point the light misses is: 1 without a light.
    ambient: f32,
}

struct ShadedVaryings {
    @invariant @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) position: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) light_position: vec3<f32>,
}

// Separate from `ShadedVaryings` so `@invariant` stays on the vertex output:
// GLSL ES 3.00 rejects `invariant gl_FragCoord;` in fragment shaders.
struct ShadedFragmentInput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) position: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) light_position: vec3<f32>,
}

@group(3) @binding(0) var<uniform> shaded: ShadedUniforms;

fn shaded_param(index: u32) -> f32 {
    return shaded.params[index / 4u][index % 4u];
}

@vertex
fn mesh_shaded_vs(input: VertexInput) -> ShadedVaryings {
    var output: ShadedVaryings;
    let position = vec4<f32>(input.position, 1.0);
    output.clip_position = mesh.clip_from_model * position;
    output.light_position = (mesh.light_clip_from_model * position).xyz;
    output.uv = input.uv;
    output.position = input.position;
    output.normal = input.normal;
    return output;
}

// The point the app's shader colours: `color` of the content and
// `visibility` of the light reach it.
fn shaded_surface(input: ShadedFragmentInput, color: vec4<f32>, visibility: f32) -> ShadedSurface {
    var surface: ShadedSurface;
    surface.color = color;
    surface.uv = input.uv;
    surface.position = input.position;
    surface.eye = shaded.eye.xyz;
    surface.to_eye = normalize(shaded.eye.xyz - input.position);
    let normal = normalize(input.normal);
    surface.normal = select(-normal, normal, dot(normal, surface.to_eye) >= 0.0);
    let lit_scene = shaded.light.w >= 0.0;
    surface.to_light = select(vec3<f32>(0.0), -shaded.light.xyz, lit_scene);
    surface.lit = select(1.0, visibility, lit_scene);
    surface.ambient = select(1.0, shaded.light.w, lit_scene);
    return surface;
}

@fragment
fn mesh_shaded_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    let coverage = outline_coverage(input.uv);
    let color = content_color(input.uv);
    if (color.a < 1.0 / 255.0) {
        discard;
    }
    return shade(shaded_surface(input, color, 1.0)) * (mesh.params.x * coverage);
}

// `mesh_shaded_fs` of a surface that hides all that lies behind it: its
// content, its shader and its alpha leave nothing of that. A GPU skips a pixel
// that a nearer surface covers only where no draw discards or blends.
@fragment
fn mesh_shaded_opaque_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    return shade(shaded_surface(input, content_color(input.uv), 1.0));
}

// `mesh_shaded_shadowed_fs` of such a surface.
@fragment
fn mesh_shaded_shadowed_opaque_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    var visibility = 1.0;
    if (shaded.light.w >= 0.0) {
        visibility = shadow_visibility_hard(input.light_position);
    }
    return shade(shaded_surface(input, content_color(input.uv), visibility));
}

@fragment
fn mesh_shaded_shadowed_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    let coverage = outline_coverage(input.uv);
    let color = content_color(input.uv);
    if (color.a < 1.0 / 255.0) {
        discard;
    }
    var visibility = 1.0;
    if (shaded.light.w >= 0.0) {
        visibility = shadow_visibility_hard(input.light_position);
    }
    return shade(shaded_surface(input, color, visibility)) * (mesh.params.x * coverage);
}

@fragment
fn mesh_shaded_shadowed_soft_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    let depth_slope = receiver_plane_depth_bias(input.light_position);
    let coverage = outline_coverage(input.uv);
    let color = content_color(input.uv);
    if (color.a < 1.0 / 255.0) {
        discard;
    }
    let visibility = shadow_visibility_soft(input.light_position, input.clip_position.xy, depth_slope);
    return shade(shaded_surface(input, color, visibility)) * (mesh.params.x * coverage);
}

@fragment
fn mesh_shaded_shadowed_soft_masked_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    let depth_slope = receiver_plane_depth_bias(input.light_position);
    let coverage = outline_coverage(input.uv);
    let color = content_color(input.uv);
    if (color.a < 1.0 / 255.0) {
        discard;
    }
    let visibility = shadow_visibility_half(
        input.light_position,
        input.clip_position.xy,
        input.clip_position.z,
        depth_slope,
    );
    return shade(shaded_surface(input, color, visibility)) * (mesh.params.x * coverage);
}

// A shaded surface in a portal's space, which shows only beyond its
// window's plane.
@fragment
fn mesh_shaded_portal_fs(input: ShadedFragmentInput) -> @location(0) vec4<f32> {
    let coverage = outline_coverage(input.uv);
    let scene_position = (mesh.scene_from_model * vec4<f32>(input.position, 1.0)).xyz;
    let color = content_color(input.uv);
    if (before_window(scene_position) | (color.a < 1.0 / 255.0)) {
        discard;
    }
    return shade(shaded_surface(input, color, 1.0)) * (mesh.params.x * coverage);
}
