// A glyph whose quad is one pixel for each of its texels. `head` holds the bits
// of its left and top, then the left and top of its texels in the atlas and
// their width and height, each pair in the halves of one number: the position
// stage loads one attribute.
struct GlyphInstance {
    @location(0) head: vec4<u32>,
    @location(1) color: vec4<f32>,
}

// A glyph of a layer drawn in place under a turn: the quad in the layer's
// device space, its turn (row-major) and the turn's translation in
// `translation.xy`. Its batch binds the identity.
struct TurnedGlyphInstance {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) uv_bounds: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) turn: vec4<f32>,
    @location(5) translation: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) uv_bounds: vec4<f32>,
}

// The prefix of the viewport uniform the shape stage documents: the
// segment's transform into its target, the identity unless a layer is
// drawn in place, and the origin a retained run's vertices sit at, which is
// added before the transform exactly as the shared path adds it on the CPU.
struct Uniforms {
    viewport: vec2<f32>,
    viewport_offset: vec2<f32>,
    transform: vec4<f32>,
    translation: vec2<f32>,
    reserved: vec2<f32>,
    inverse: vec4<f32>,
    origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

// The batch's depth in a pass that lays opaque interiors down first: its
// place in the pass's order from `uniforms.reserved.x`, on the step the
// shape stage's records use (`record_depth`), so later interiors hide it.
const DEPTH_STEP: f32 = 1.0 / 65535.0;

fn batch_depth() -> f32 {
    return max(1.0 - (uniforms.reserved.x + 1.0) * DEPTH_STEP, 0.0);
}

@group(1) @binding(0)
var glyph_texture: texture_2d<f32>;

@group(1) @binding(1)
var glyph_sampler: sampler;

fn segment_position(corner: vec2<f32>) -> vec2<f32> {
    let position = corner + uniforms.origin;
    return vec2<f32>(
        uniforms.transform.x * position.x + uniforms.transform.y * position.y,
        uniforms.transform.z * position.x + uniforms.transform.w * position.y,
    ) + uniforms.translation;
}

fn clip_position(placed: vec2<f32>) -> vec4<f32> {
    let x = ((placed.x - uniforms.viewport_offset.x) / uniforms.viewport.x) * 2.0 - 1.0;
    let y = 1.0 - ((placed.y - uniforms.viewport_offset.y) / uniforms.viewport.y) * 2.0;
    return vec4<f32>(x, y, batch_depth(), 1.0);
}

// Where the atlas holds what lies `offset` texels from the glyph's first one. A
// texel's share of the side is 2 to the power that the glyph names.
fn atlas_place(glyph: GlyphInstance, offset: vec2<f32>) -> vec2<f32> {
    let first = vec2<u32>(glyph.head.z, glyph.head.z >> 14u) & vec2<u32>(0x3fffu);
    let texel = bitcast<f32>((127u - (glyph.head.z >> 28u)) << 23u);
    return (vec2<f32>(first) + offset) * texel;
}

// Each instance is one glyph quad drawn as a four-corner triangle strip:
// corner 0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right. This is
// whether a corner lies at the right and at the bottom.
fn far_sides(corner: u32) -> vec2<bool> {
    return vec2<bool>((corner & 1u) != 0u, corner >= 2u);
}

// The corner's way from the glyph's left top one.
fn corner_offset(corner: u32, glyph: GlyphInstance) -> vec2<f32> {
    let size = vec2<f32>(vec2<u32>(glyph.head.w & 0xffffu, glyph.head.w >> 16u));
    return select(vec2<f32>(0.0), size, far_sides(corner));
}

@vertex
fn glyph_atlas_vs_main(
    @builtin(vertex_index) corner: u32,
    glyph: GlyphInstance,
) -> VertexOutput {
    let offset = corner_offset(corner, glyph);
    return VertexOutput(
        clip_position(segment_position(bitcast<vec2<f32>>(glyph.head.xy) + offset)),
        glyph.color,
        atlas_place(glyph, offset),
        vec4<f32>(
            atlas_place(glyph, vec2<f32>(0.5)),
            atlas_place(glyph, corner_offset(3u, glyph) - 0.5),
        ),
    );
}

@vertex
fn glyph_atlas_turned_vs_main(
    @builtin(vertex_index) corner: u32,
    glyph: TurnedGlyphInstance,
) -> VertexOutput {
    let far = far_sides(corner);
    let segment = segment_position(select(glyph.rect.xy, glyph.rect.zw, far));
    let placed = vec2<f32>(
        glyph.turn.x * segment.x + glyph.turn.y * segment.y,
        glyph.turn.z * segment.x + glyph.turn.w * segment.y,
    ) + glyph.translation.xy;
    return VertexOutput(
        clip_position(placed),
        glyph.color,
        select(glyph.uv.xy, glyph.uv.zw, far),
        glyph.uv_bounds,
    );
}

@fragment
fn glyph_atlas_fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let uv = clamp(input.uv, input.uv_bounds.xy, input.uv_bounds.zw);
    let coverage = textureSampleLevel(glyph_texture, glyph_sampler, uv, 0.0).r;
    return vec4<f32>(input.color.rgb, input.color.a * coverage);
}

// A plain glyph quad on whole pixels at one texel a pixel: every fragment
// samples the center of one of the glyph's texels, so it needs no clamp
// and its bounds are not carried.
struct AlignedVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
}

@vertex
fn glyph_atlas_aligned_vs_main(
    @builtin(vertex_index) corner: u32,
    glyph: GlyphInstance,
) -> AlignedVertexOutput {
    let offset = corner_offset(corner, glyph);
    let corner_place = bitcast<vec2<f32>>(glyph.head.xy) + offset;
    return AlignedVertexOutput(
        clip_position(corner_place + uniforms.origin + uniforms.translation),
        glyph.color,
        atlas_place(glyph, offset),
    );
}

@fragment
fn glyph_atlas_aligned_fs_main(input: AlignedVertexOutput) -> @location(0) vec4<f32> {
    let coverage = textureSampleLevel(glyph_texture, glyph_sampler, input.uv, 0.0).r;
    return vec4<f32>(input.color.rgb, input.color.a * coverage);
}
