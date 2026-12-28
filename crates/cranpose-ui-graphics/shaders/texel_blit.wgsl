// Layers drawn at their nearest texels, many of one texture in one draw.
@group(0) @binding(0) var input_texture: texture_2d<f32>;

struct LayerInput {
    // The left, top, right and bottom of its pixels, in clip space.
    @location(0) dest_clip: vec4<f32>,
    // The left, top, right and bottom of its texels.
    @location(1) texels: vec4<f32>,
    // Its alpha, its depth, which is its place in a pass that lays opaque
    // interiors down first, and half the size of its rounded clip.
    @location(2) alpha_depth_half: vec4<f32>,
    // The left, top, right and bottom of its pixels, from the clip's middle.
    @location(3) places: vec4<f32>,
    // The clip's radii: top left, top right, bottom left, bottom right.
    @location(4) radii: vec4<f32>,
}

// The edges of a layer's pixels and texels are whole, so the place at a pixel's
// centre lies in the layer and needs no clamp to it.
struct TexelOutput {
    @builtin(position) position: vec4<f32>,
    // The place in the texture, and the alpha.
    @location(0) texel_alpha: vec3<f32>,
}

struct RoundedOutput {
    @builtin(position) position: vec4<f32>,
    // The place in the texture, and from the middle of the clip.
    @location(0) texel_place: vec4<f32>,
    @location(1) @interpolate(flat) half_alpha: vec3<f32>,
    @location(2) @interpolate(flat) radii: vec4<f32>,
}

fn corner(vertex_index: u32, edges: vec4<f32>) -> vec2<f32> {
    let along = vec2<f32>(f32(vertex_index & 1u), f32(vertex_index >> 1u));
    return mix(edges.xy, edges.zw, along);
}

@vertex
fn texel_blit_vs(@builtin(vertex_index) vertex_index: u32, layer: LayerInput) -> TexelOutput {
    return TexelOutput(
        vec4<f32>(corner(vertex_index, layer.dest_clip), layer.alpha_depth_half.y, 1.0),
        vec3<f32>(corner(vertex_index, layer.texels), layer.alpha_depth_half.x),
    );
}

@fragment
fn texel_blit_fs(input: TexelOutput) -> @location(0) vec4<f32> {
    return textureLoad(input_texture, vec2<i32>(input.texel_alpha.xy), 0) * input.texel_alpha.z;
}

@vertex
fn rounded_texel_blit_vs(
    @builtin(vertex_index) vertex_index: u32,
    layer: LayerInput,
) -> RoundedOutput {
    return RoundedOutput(
        vec4<f32>(corner(vertex_index, layer.dest_clip), layer.alpha_depth_half.y, 1.0),
        vec4<f32>(corner(vertex_index, layer.texels), corner(vertex_index, layer.places)),
        vec3<f32>(layer.alpha_depth_half.zw, layer.alpha_depth_half.x),
        layer.radii,
    );
}

@fragment
fn rounded_texel_blit_fs(input: RoundedOutput) -> @location(0) vec4<f32> {
    let edge = sdf_rounded_rect(input.texel_place.zw, input.half_alpha.xy, input.radii);
    let coverage = 1.0 - smoothstep(-0.5, 0.5, edge);
    if (coverage <= 0.001) {
        discard;
    }
    let texel = textureLoad(input_texture, vec2<i32>(input.texel_place.xy), 0);
    return texel * (input.half_alpha.z * coverage);
}
