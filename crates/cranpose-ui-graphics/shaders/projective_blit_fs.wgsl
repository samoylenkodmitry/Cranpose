override PROJECTIVE_TEXELS: bool = false;
override PROJECTIVE_ROUNDED: bool = false;

struct VertexInput {
    @location(0) position: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
}

struct ProjectiveBlitUniforms {
    viewport: vec2<f32>,
    source_size: vec2<f32>,
    inverse_row0: vec4<f32>,
    inverse_row1: vec4<f32>,
    inverse_row2: vec4<f32>,
    alpha: vec4<f32>,
    sampling: vec4<f32>,
    source_region: vec4<f32>,
    // x = the quad's depth: its place in a pass that lays opaque interiors down first
    depth: vec4<f32>,
    // The layer's rounded clip in the surface's pixels, which only
    // PROJECTIVE_ROUNDED reads: x, y, width, height.
    mask_rect: vec4<f32>,
    // top_left, top_right, bottom_left, bottom_right
    mask_radii: vec4<f32>,
}

@group(0) @binding(0) var input_texture: texture_2d<f32>;
@group(0) @binding(1) var input_sampler: sampler;
@group(1) @binding(0) var<uniform> blit: ProjectiveBlitUniforms;
