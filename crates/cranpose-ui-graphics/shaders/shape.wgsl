// Shared structs
//
// Everything the fragment shader needs from a record rides here as a flat
// varying instead of being re-fetched per fragment. The vertex shader runs
// a few times per record; the fragment shader runs once per covered pixel —
// thousands of times more in an overdraw-heavy scene — and a dynamically
// indexed array cannot be promoted to registers, so every one of those
// fragment fetches was a real memory load. Flat varyings move that traffic
// to the (otherwise idle) varying interpolator. Only the gradient-stop walk
// for ramps longer than four stops is still fetched per fragment, and solid
// brushes never touch it.
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(2) world_pos: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) gradient_params: vec4<f32>,
    @location(6) @interpolate(flat) clip_rect: vec4<f32>,
    @location(7) @interpolate(flat) stroke_params: vec4<f32>,
    @location(8) @interpolate(flat) arc_params: vec4<f32>,
    // The brush kind with its stop count above `BRUSH_COUNT_SHIFT`, the
    // first stop, the corner radius of `clip_rect` in device pixels as f32
    // bits (only a pipeline with `SHAPE_ROUNDED_CLIP` writes or reads it),
    // and the tile mode. The radius takes no vector of its own: WebGL counts
    // `@builtin(position)`, which `fs_main` reads, against its 15 varying
    // vectors, and ANGLE fails to link a 16th.
    @location(9) @interpolate(flat) brush: vec4<u32>,
    @location(10) @interpolate(flat) stop_offsets: vec4<f32>,
    @location(11) @interpolate(flat) stop_color0: vec4<f32>,
    @location(12) @interpolate(flat) stop_color1: vec4<f32>,
    @location(13) @interpolate(flat) stop_color2: vec4<f32>,
    @location(14) @interpolate(flat) stop_color3: vec4<f32>,
}

// Where `brush.x` keeps the stop count, above the brush kind.
const BRUSH_COUNT_SHIFT: u32 = 8u;
const BRUSH_KIND_MASK: u32 = 0xFFu;

// What a solid batch's fragments need: `VertexOutput` without the brush
// and its stops. A tiling GPU writes every vertex's varyings to memory
// and reads them back per primitive, so a scene of many small solid
// shapes pays for each vector here, whether or not a fragment reads it.
struct SolidOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(2) world_pos: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) clip_rect: vec4<f32>,
    @location(6) @interpolate(flat) stroke_params: vec4<f32>,
    @location(7) @interpolate(flat) arc_params: vec4<f32>,
}

fn solid_output(full: VertexOutput) -> SolidOutput {
    var output: SolidOutput;
    output.clip_position = full.clip_position;
    output.color = full.color;
    output.world_pos = full.world_pos;
    output.rect = full.rect;
    output.radii = full.radii;
    output.clip_rect = full.clip_rect;
    output.stroke_params = full.stroke_params;
    output.arc_params = full.arc_params;
    return output;
}

fn full_output(solid: SolidOutput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = solid.clip_position;
    output.color = solid.color;
    output.world_pos = solid.world_pos;
    output.rect = solid.rect;
    output.radii = solid.radii;
    output.clip_rect = solid.clip_rect;
    output.stroke_params = solid.stroke_params;
    output.arc_params = solid.arc_params;
    output.gradient_params = vec4<f32>(0.0);
    output.brush = vec4<u32>(0u);
    output.stop_offsets = vec4<f32>(0.0);
    output.stop_color0 = vec4<f32>(0.0);
    output.stop_color1 = vec4<f32>(0.0);
    output.stop_color2 = vec4<f32>(0.0);
    output.stop_color3 = vec4<f32>(0.0);
    return output;
}

// What a solid fill drawn flat needs: `SolidOutput` without the position
// its fragments read from the fragment coordinate instead, the stroke vector
// whose only use for a fill is the turned flag, and the arc vector, which
// carries a fill's interior only for a batch that tests it and a solid batch
// never does (see `ShapeVariant::of_segment`). A tiling GPU stores every
// vector a vertex writes, so the lean set saves the vertex stage those stores.
struct ClippedFillOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) clip_rect: vec4<f32>,
}

fn clipped_fill_output(full: VertexOutput) -> ClippedFillOutput {
    return ClippedFillOutput(full.clip_position, full.color, full.rect, full.radii, full.clip_rect);
}

fn full_from_clipped_fill(fill: ClippedFillOutput) -> VertexOutput {
    var solid: SolidOutput;
    solid.clip_position = fill.clip_position;
    solid.color = fill.color;
    solid.world_pos = vec4<f32>(0.0, 0.0, vec2<f32>(UNDITHERED));
    solid.rect = fill.rect;
    solid.radii = fill.radii;
    solid.clip_rect = fill.clip_rect;
    solid.stroke_params = vec4<f32>(0.0);
    solid.arc_params = vec4<f32>(0.0);
    return full_output(solid);
}

// `ClippedFillOutput` under a rounded clip: the clip's radius, and `interior`,
// a rect inside both the fill's corners and the clip's (see
// `rounded_fill_interior`), whose pixels the fill covers whole.
struct RoundedFillOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) clip_rect: vec4<f32>,
    @location(6) @interpolate(flat) interior: vec4<f32>,
    @location(7) @interpolate(flat) clip_radius: f32,
}

fn rounded_fill_output(full: VertexOutput) -> RoundedFillOutput {
    let clip_radius = bitcast<f32>(full.brush.z);
    return RoundedFillOutput(
        full.clip_position,
        full.color,
        full.rect,
        full.radii,
        full.clip_rect,
        rounded_fill_interior(full.rect, full.radii, full.clip_rect, clip_radius),
        clip_radius,
    );
}

// A rect where both the fill's coverage and its rounded clip's are whole:
// the fill's interior (see `fill_interior`) cut to the clip's band that
// keeps more of it. Inside the clip's rect inset by half a pixel, and across
// or down also by its radius, the clip's distance field is half a pixel or
// more inside. A record with no clip has no clip edge to keep off.
fn rounded_fill_interior(
    rect: vec4<f32>,
    radii: vec4<f32>,
    clip_rect: vec4<f32>,
    clip_radius: f32,
) -> vec4<f32> {
    let fill = fill_interior(rect, radii);
    if ((clip_rect.z <= 0.0) | (clip_rect.w <= 0.0)) {
        return fill;
    }
    let edges = vec4<f32>(clip_rect.xy, clip_rect.xy + clip_rect.zw);
    let side = max(clip_radius, 0.5);
    let across = rect_overlap(fill, edges + vec4<f32>(side, 0.5, -side, -0.5));
    let down = rect_overlap(fill, edges + vec4<f32>(0.5, side, -0.5, -side));
    return larger_rect(across, down);
}

fn rect_overlap(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(max(a.xy, b.xy), min(a.zw, b.zw));
}

// `b` where it covers more than `a`, else `a`.
fn larger_rect(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return select(a, b, rect_area(b) > rect_area(a));
}

fn full_from_rounded_fill(fill: RoundedFillOutput) -> VertexOutput {
    var clipped: ClippedFillOutput;
    clipped.clip_position = fill.clip_position;
    clipped.color = fill.color;
    clipped.rect = fill.rect;
    clipped.radii = fill.radii;
    clipped.clip_rect = fill.clip_rect;
    var output = full_from_clipped_fill(clipped);
    output.brush.z = bitcast<u32>(fill.clip_radius);
    return output;
}

// `RoundedFillOutput` for a stroke: in place of the interior its hole (see
// `stroke_hole`), and its stroke vector, whose unused z carries the clip's
// radius.
struct RoundedStrokeOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
    @location(5) @interpolate(flat) clip_rect: vec4<f32>,
    @location(6) @interpolate(flat) hole: vec4<f32>,
    @location(8) @interpolate(flat) stroke_params: vec4<f32>,
}

// Where the stroke `sdf_stroked_rounded_rect` draws for `rect`, `radii` and
// `width` covers no pixel, as the half sizes about the rect's centre of two
// rects: the inner edge's rect inset by half a pixel, and across (xy) or
// down (zw) also by its largest radius. There the inner distance field is
// half a pixel or more inside, so the stroke's is half a pixel or more
// outside. A negative half size leaves that rect empty.
fn stroke_hole(rect: vec4<f32>, radii: vec4<f32>, width: f32) -> vec4<f32> {
    let hw = vec2<f32>(max(width * 0.5, 0.0));
    let half_size = rect.zw * 0.5;
    let inner = max(max(half_size - hw, vec2<f32>(0.0)) - hw, vec2<f32>(0.0));
    let inner_radii = max(radii - hw.xxxx, vec4<f32>(0.0));
    let inset = max(max(max(inner_radii.x, inner_radii.y), max(inner_radii.z, inner_radii.w)), 0.5);
    return vec4<f32>(inner - vec2<f32>(inset, 0.5), inner - vec2<f32>(0.5, inset));
}

fn rounded_stroke_output(full: VertexOutput) -> RoundedStrokeOutput {
    let hole = stroke_hole(full.rect, full.radii, full.stroke_params.x);
    return RoundedStrokeOutput(
        full.clip_position,
        full.color,
        full.rect,
        full.radii,
        full.clip_rect,
        hole,
        vec4<f32>(full.stroke_params.xy, bitcast<f32>(full.brush.z), 0.0),
    );
}

fn full_from_rounded_stroke(stroke: RoundedStrokeOutput) -> VertexOutput {
    var clipped: ClippedFillOutput;
    clipped.clip_position = stroke.clip_position;
    clipped.color = stroke.color;
    clipped.rect = stroke.rect;
    clipped.radii = stroke.radii;
    clipped.clip_rect = stroke.clip_rect;
    var output = full_from_clipped_fill(clipped);
    output.stroke_params = vec4<f32>(stroke.stroke_params.xy, 0.0, 0.0);
    output.brush.z = bitcast<u32>(stroke.stroke_params.z);
    return output;
}

// `ClippedFillOutput` without the clip an unclipped fill has none of.
struct PlainFillOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
}

fn plain_fill_output(full: VertexOutput) -> PlainFillOutput {
    return PlainFillOutput(full.clip_position, full.color, full.rect, full.radii);
}

fn full_from_plain_fill(plain: PlainFillOutput) -> VertexOutput {
    return full_from_clipped_fill(
        ClippedFillOutput(plain.clip_position, plain.color, plain.rect, plain.radii, vec4<f32>(0.0)),
    );
}

struct DitheredFillOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) dither: vec2<f32>,
    @location(3) @interpolate(flat) rect: vec4<f32>,
    @location(4) @interpolate(flat) radii: vec4<f32>,
}

fn dithered_fill_output(full: VertexOutput) -> DitheredFillOutput {
    return DitheredFillOutput(full.clip_position, full.color, full.world_pos.zw, full.rect, full.radii);
}

fn full_from_dithered_fill(fill: DitheredFillOutput) -> VertexOutput {
    var output = full_from_plain_fill(PlainFillOutput(fill.clip_position, fill.color, fill.rect, fill.radii));
    output.world_pos = vec4<f32>(0.0, 0.0, fill.dither);
    return output;
}

// What a slice of a path fill drawn flat needs: its colour, its edges, with
// which sides are open in the signs of their lengths, and its clip. A tiling
// GPU stores every vector a vertex writes, and a sparkline's fill takes a
// slice for each of its points, so the set is kept to these.
struct SliceOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) edges: vec4<f32>,
    @location(2) @interpolate(flat) bottom: vec4<f32>,
    @location(3) @interpolate(flat) clip_rect: vec4<f32>,
}

struct FlatSlice {
    slice: SliceOutput,
    position: vec2<f32>,
}

// `SliceOutput` for a linear gradient between two stops: the stops, and the
// vertex's place in the dither pattern and between the stops. Where it lies
// between them is affine, so it interpolates exactly, and the fragment
// clamps it as the gradient sampler clamps its own.
struct GradientSliceOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) edges: vec4<f32>,
    @location(2) @interpolate(flat) bottom: vec4<f32>,
    @location(3) @interpolate(flat) clip_rect: vec4<f32>,
    @location(4) @interpolate(flat) color_end: vec4<f32>,
    @location(5) ramp: vec3<f32>,
}

// `GradientSliceOutput` for a slice under a rounded clip: the clip's corner
// radius, 0 when the clip leaves the slice whole, and `interior`, a rect that
// the slice and the clip both cover whole (see `slice_interior`). A solid
// slice draws through it too, its colour both stops.
struct RoundedSliceOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) @interpolate(flat) edges: vec4<f32>,
    @location(2) @interpolate(flat) bottom: vec4<f32>,
    @location(3) @interpolate(flat) clip_rect: vec4<f32>,
    @location(4) @interpolate(flat) color_end: vec4<f32>,
    @location(5) ramp: vec3<f32>,
    @location(6) @interpolate(flat) interior: vec4<f32>,
    @location(7) @interpolate(flat) clip_radius: f32,
}

struct GradientFillOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec4<f32>,
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) radii: vec4<f32>,
    @location(3) @interpolate(flat) clip_rect: vec4<f32>,
    @location(4) @interpolate(flat) gradient_params: vec4<f32>,
    @location(5) @interpolate(flat) brush: vec4<u32>,
    @location(6) @interpolate(flat) stop_offsets: vec4<f32>,
    @location(7) @interpolate(flat) stop_color0: vec4<f32>,
    @location(8) @interpolate(flat) stop_color1: vec4<f32>,
    @location(9) @interpolate(flat) stop_color2: vec4<f32>,
    @location(10) @interpolate(flat) stop_color3: vec4<f32>,
}

fn gradient_fill_output(full: VertexOutput) -> GradientFillOutput {
    var output: GradientFillOutput;
    output.clip_position = full.clip_position;
    output.world_pos = full.world_pos;
    output.rect = full.rect;
    output.radii = full.radii;
    output.clip_rect = full.clip_rect;
    output.gradient_params = full.gradient_params;
    output.brush = full.brush;
    if ((SHAPE_TURNS == TURNS_MIXED) & turned_by(full.stroke_params.y)) {
        output.brush.w = output.brush.w | BRUSH_TURNED;
    }
    output.stop_offsets = full.stop_offsets;
    output.stop_color0 = full.stop_color0;
    output.stop_color1 = full.stop_color1;
    output.stop_color2 = full.stop_color2;
    output.stop_color3 = full.stop_color3;
    return output;
}

fn full_from_gradient_fill(fill: GradientFillOutput) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = fill.clip_position;
    output.color = vec4<f32>(0.0);
    output.world_pos = fill.world_pos;
    output.rect = fill.rect;
    output.radii = fill.radii;
    output.gradient_params = fill.gradient_params;
    output.clip_rect = fill.clip_rect;
    let turned = (SHAPE_TURNS == TURNS_MIXED) & ((fill.brush.w & BRUSH_TURNED) != 0u);
    output.stroke_params = vec4<f32>(0.0, select(0.0, f32(SHAPE_FLAG_TURNED), turned), 0.0, 0.0);
    output.arc_params = select(vec4<f32>(0.0), fill_bands(fill.rect, fill.radii), SHAPE_INTERIOR);
    output.brush = select(fill.brush, vec4<u32>(fill.brush.xyz, fill.brush.w & ~BRUSH_TURNED), SHAPE_TURNS == TURNS_MIXED);
    output.stop_offsets = fill.stop_offsets;
    output.stop_color0 = fill.stop_color0;
    output.stop_color1 = fill.stop_color1;
    output.stop_color2 = fill.stop_color2;
    output.stop_color3 = fill.stop_color3;
    return output;
}

// Where a recording lands on the device: the logical offset of its record
// space (the layer origin with the rigid snap delta folded in), the root
// scale, the clip, the dither origin and the paint every record takes.
//
//   flags bit 0  canonicalize: the placement is rigidly snapped, so every
//                device coordinate rounds to the 1/16 px grid
//   flags bit 1  clip: `clip` holds a device clip rect
//   flags bit 2  color filter: the `filter_*` columns and `color_offset` apply
//   flags bit 3  painted: the layer's alpha or filter applies, so a solid
//                colour is quantized to 8-bit sRGB first, as the CPU
//                brush resolution did; an unpainted colour passes as is
//   flags bit 4  turned: `transform` and `translation` apply
struct Placement {
    offset: vec2<f32>,
    root_scale: f32,
    flags: u32,
    clip: vec4<f32>,
    dither_origin: vec2<f32>,
    alpha: f32,
    // The corner radius of `clip` in device pixels; `0.0` for a rect clip.
    clip_radius: f32,
    // The color filter's matrix by its columns. Metal's compiler loads its
    // matrix types for a module that holds a `mat4x4`, used or not: a fifth
    // of the time that the universal pipeline takes to compile in Chrome.
    filter_red: vec4<f32>,
    filter_green: vec4<f32>,
    filter_blue: vec4<f32>,
    filter_alpha: vec4<f32>,
    color_offset: vec4<f32>,
    // The turn of the layer the records draw in place under: `transform`
    // (row-major 2x2) and `translation` carry their device space into the
    // target's. Only a placement flagged `PLACEMENT_TURNED` applies them,
    // so records of layers turned differently share a draw.
    transform: vec4<f32>,
    translation: vec2<f32>,
    // The places in the pass's order the records skip: those of the stored
    // runs drawn among the records of their arena chunk.
    depth_skip: f32,
    depth_reserved: f32,
}

// The placement of the record the vertex stage draws, which
// `record_vertex` sets once. Every helper reads it here: taken by value at
// each call, its 160 bytes were copied at every call site, and Mali's
// compiler took longer on each copy.
var<private> placement: Placement;

// The prefix the glyph stage shares. Shapes read neither the transform nor
// `origin`: a turned record carries its turn in its placement.
struct Uniforms {
    viewport: vec2<f32>,
    viewport_offset: vec2<f32>,
    transform: vec4<f32>,
    translation: vec2<f32>,
    reserved: vec2<f32>,
    inverse: vec4<f32>,
    origin: vec2<f32>,
    // Where the bodies and the curves of a stored run's records begin behind
    // its brushes, in vectors.
    record_columns: vec2<f32>,
    placement: Placement,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

struct ShapeRecord {
    rect: vec4<f32>,
    radii: vec4<f32>,
    color: vec4<f32>,
    stroke_width: f32,
    flags: u32,
    brush: u32,
    placement: u32,
    arc_geometry: vec4<f32>,
    arc_normalized: vec4<f32>,
}

// A record as its vertex stage reads it: the stroke width's bits, the flags,
// the brush and the placement, the 16 bytes between the colour and the arc,
// are one attribute, so a draw on WebGL, which points every attribute again,
// points six.
struct ShapeRecordInput {
    @location(0) rect: vec4<f32>,
    @location(1) radii: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) words: vec4<u32>,
    @location(4) arc_geometry: vec4<f32>,
    @location(5) arc_normalized: vec4<f32>,
}

fn shape_record(input: ShapeRecordInput) -> ShapeRecord {
    return ShapeRecord(
        input.rect,
        input.radii,
        input.color,
        bitcast<f32>(input.words.x),
        input.words.y,
        input.words.z,
        input.words.w,
        input.arc_geometry,
        input.arc_normalized,
    );
}

struct BrushRecord {
    kind: u32,
    tile_mode: u32,
    stop_start: u32,
    stop_count: u32,
    params: vec4<f32>,
    explicit_start: u32,
    explicit_len: u32,
    reserved: vec2<u32>,
}

struct GradientStop {
    color: vec4<f32>,
    position: vec4<f32>,
}

// The brush and stop tables are arrays of plain vectors, read back into
// records by `brush_at` and `gradient_stop_at`: GL lists every member of
// every element of a uniform array of structs, and Chrome on a Mali phone
// spent about 350 ms more linking each shape program that declared these
// 256 records as structs. The bytes are the same in either form.
@group(1) @binding(1)
var<uniform> brush_words: array<vec4<u32>, 768>;

@group(1) @binding(2)
var<uniform> gradient_stop_words: array<vec4<f32>, 512>;

fn brush_at(index: u32) -> BrushRecord {
    let first = index * 3u;
    let head = brush_words[first];
    let tail = brush_words[first + 2u];
    return BrushRecord(
        head.x,
        head.y,
        head.z,
        head.w,
        bitcast<vec4<f32>>(brush_words[first + 1u]),
        tail.x,
        tail.y,
        tail.zw,
    );
}

fn gradient_stop_at(index: u32) -> GradientStop {
    return GradientStop(gradient_stop_words[index * 2u], gradient_stop_words[index * 2u + 1u]);
}

// The placements as the words of their 160 bytes, ten to a placement, as
// the brushes are: Firefox on Windows did not link in 30 s a vertex stage
// that indexed 64 placements declared as structs, each with its matrix.
@group(1) @binding(3)
var<uniform> placement_words: array<vec4<f32>, 640>;

fn placement_at(index: u32) -> Placement {
    let first = index * 10u;
    let head = placement_words[first];
    let dither = placement_words[first + 2u];
    let tail = placement_words[first + 9u];
    return Placement(
        head.xy,
        head.z,
        bitcast<u32>(head.w),
        placement_words[first + 1u],
        dither.xy,
        dither.z,
        dither.w,
        placement_words[first + 3u],
        placement_words[first + 4u],
        placement_words[first + 5u],
        placement_words[first + 6u],
        placement_words[first + 7u],
        placement_words[first + 8u],
        tail.xy,
        tail.z,
        tail.w,
    );
}

const RECORD_KIND_ROUND_RECT: u32 = 1u;
const RECORD_KIND_ARC: u32 = 2u;
const RECORD_KIND_LINE: u32 = 3u;
const RECORD_STROKED: u32 = 4u;
const RECORD_CAP_SHIFT: u32 = 3u;
const RECORD_JOIN_SHIFT: u32 = 5u;
const RECORD_BAND_CAP_SHIFT: u32 = 16u;
const RECORD_ARC_DEGENERATE: u32 = 262144u;
const RECORD_ARC_BANDED: u32 = 1048576u;
const RECORD_BAND_CLASS_SHIFT: u32 = 21u;
const RECORD_BAND_CLASS_MASK: u32 = 7u;
const RECORD_VERTEX_GRADIENT: u32 = 16777216u;
// A fill that a later opaque interior of its pass partly hides: it draws as
// the strip of four quads between its rect and the hidden part.
// `arc_geometry` holds the device edges of that part (`run_store::occlusion_cut`).
const RECORD_FRAMED: u32 = 33554432u;

const BRUSH_LINEAR: u32 = 1u;
const BRUSH_RADIAL: u32 = 2u;
const BRUSH_SWEEP: u32 = 3u;

const PLACEMENT_CANONICALIZE: u32 = 1u;
const PLACEMENT_CLIPPED: u32 = 2u;
const PLACEMENT_FILTERED: u32 = 4u;
const PLACEMENT_PAINTED: u32 = 8u;
const PLACEMENT_TURNED: u32 = 16u;
// A rounded clip that a clip above cuts: the paint's scissor makes the cut,
// and the interior pre-pass, which draws without it, leaves the record out.
const PLACEMENT_ROUNDING_CUT: u32 = 32u;

// A band's slack beyond its ring, in device pixels, so every pixel the
// fragment stage anti-aliases lies inside the strip.
const BAND_MARGIN: f32 = 0.5 + 1.0 / 16.0;
const BAND_ANGULAR_PAD: f32 = 0.001;
const BAND_MAX_STEP: f32 = 1.5707963267948966;
const INFINITE_GRADIENT_POINT: f32 = 1.0e30;

// Which tier a pipeline draws from. The store tier draws one recording from
// its retained buffers under the placement in `uniforms`; the arena tier
// draws many small recordings copied into one buffer, each record naming
// its placement.
const TIER_STORE: u32 = 0u;
const TIER_ARENA: u32 = 1u;
const TIER_EITHER: u32 = 2u;
override SHAPE_TIER: u32 = TIER_STORE;
// Whether banded arcs draw as strips on this tier; false on the uniform
// floor, which draws every record as its quad.
override SHAPE_BANDS: bool = true;
override SHAPE_TRIG_FILLED: bool = false;
// Which records the pipeline draws turned: a layer drawn in place under a
// turn grows its quads by `BAND_MARGIN`, so the pixels a turned edge
// crosses outside the rect are shaded too, and its fragments evaluate their
// distance fields at the position before the turn. 0 draws none turned and
// 1 draws every record turned, each compiling only its own path; 2 reads
// each placement's `PLACEMENT_TURNED` and takes the path it names, so a pass
// that alternates between flat and turned records does not split its draws
// at every change, for a flag test per fragment.
override SHAPE_TURNS: u32 = 0u;
const TURNS_NONE: u32 = 0u;
const TURNS_ALL: u32 = 1u;
const TURNS_MIXED: u32 = 2u;

fn placement_turned() -> bool {
    return (SHAPE_TURNS == TURNS_ALL)
        | ((SHAPE_TURNS == TURNS_MIXED) & ((placement.flags & PLACEMENT_TURNED) != 0u));
}

// The bit of `stroke_params.y` that tells the fragment stage its record is
// turned; the shape kind, cap and join take the six below it.
const SHAPE_FLAG_TURNED: u32 = 64u;
// Where a gradient fill, which carries no stroke parameters, keeps that bit:
// the top of `brush.w`, above the tile mode.
const BRUSH_TURNED: u32 = 0x80000000u;
fn record_placement(record: ShapeRecord) -> Placement {
    if ((SHAPE_TIER == TIER_ARENA)
        | ((SHAPE_TIER == TIER_EITHER) & (uniforms.reserved.y == f32(TIER_ARENA)))) {
        return placement_at(record.placement);
    }
    return uniforms.placement;
}

// The device coordinates the CPU would have written: rounded to the 1/16
// device pixel grid when the placement is snapped, so a rigidly moving
// subtree lands on the same sub-pixel phase every frame. Four at a time:
// Mali's compiler expands every call, and a call per coordinate took it
// longer.
fn device_coordinates(values: vec4<f32>, canonicalize: bool) -> vec4<f32> {
    return select(values, sign(values) * floor(abs(values) * 16.0 + 0.5) / 16.0, canonicalize);
}

struct RecordGeometry {
    // The device rect the record rasterizes: the stroke's outer half
    // included, canonicalized under a snapped placement.
    rect: vec4<f32>,
    canonicalize: bool,
    scale: f32,
    trig: vec4<f32>,
}

fn record_geometry(record: ShapeRecord) -> RecordGeometry {
    let kind = record.flags & 3u;
    let stroked = (DRAWS_STROKES | DRAWS_LINES)
        & ((record.flags & RECORD_STROKED) != 0u && kind != RECORD_KIND_ARC);
    let half_width = select(0.0, record.stroke_width * 0.5, stroked);
    let scale = placement.root_scale;
    let canonicalize = (placement.flags & PLACEMENT_CANONICALIZE) != 0u;
    let edges = device_coordinates(
        (vec4<f32>(record.rect.xy - half_width, record.rect.xy + record.rect.zw + half_width)
            + placement.offset.xyxy) * scale,
        canonicalize,
    );
    var geometry: RecordGeometry;
    geometry.rect = vec4<f32>(edges.xy, edges.zw - edges.xy);
    geometry.canonicalize = canonicalize;
    geometry.scale = scale;
    if (DRAWS_ARCS & (kind == RECORD_KIND_ARC)) {
        geometry.trig = arc_row(record);
    } else if (DRAWS_BANDS & ((record.flags & RECORD_ARC_BANDED) != 0u)) {
        geometry.trig = FULL_TURN_TRIG;
    }
    return geometry;
}

// The colour a record paints with under its placement. An unpainted
// placement passes the colour through; a painting one quantizes it to
// 8-bit sRGB, applies the layer alpha and then the colour filter, in the
// order the CPU brush resolution applies them.
fn paint(color: vec4<f32>) -> vec4<f32> {
    if ((placement.flags & PLACEMENT_PAINTED) == 0u) {
        return color;
    }
    var painted = floor(clamp(color, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0 + 0.5) / 255.0;
    painted.a = clamp(painted.a * placement.alpha, 0.0, 1.0);
    if ((placement.flags & PLACEMENT_FILTERED) != 0u) {
        let filtered = placement.filter_red * painted.r + placement.filter_green * painted.g
            + placement.filter_blue * painted.b + placement.filter_alpha * painted.a;
        painted = clamp(filtered + placement.color_offset, vec4<f32>(0.0), vec4<f32>(1.0));
    }
    return painted;
}

// Gradient endpoint coordinates: relative to the record's device rect,
// with an infinite coordinate meaning the rect's far edge (positive) or
// origin.
fn resolve_gradient_points(origin: vec4<f32>, extent: vec4<f32>, value: vec4<f32>) -> vec4<f32> {
    return select(
        select(origin, origin + extent, value > vec4<f32>(0.0)),
        origin + value,
        abs(value) < vec4<f32>(INFINITE_GRADIENT_POINT),
    );
}

fn resolved_radii(record: ShapeRecord, scale: f32) -> vec4<f32> {
    let limit = max(min(record.rect.z, record.rect.w) * 0.5, 0.0);
    // The record stores top-left, top-right, bottom-right, bottom-left; the
    // fragment stage reads top-left, top-right, bottom-left, bottom-right.
    let stored = vec4<f32>(record.radii.x, record.radii.y, record.radii.w, record.radii.z);
    return clamp(stored, vec4<f32>(0.0), vec4<f32>(limit)) * scale;
}

// Of the two bands a fill's corners leave whole, half a pixel inside every
// edge, the larger: the band between the left and right corners spans the
// full height, the one between the top and bottom corners the full width, so
// a wide card keeps its long edges out of the distance field. `radii` is
// top-left, top-right, bottom-left, bottom-right. A gradient fill derives its
// interior per fragment from these alone: the inset rect `fill_interior`
// weighs too would cost every fragment more arithmetic than its pixels save.
fn fill_bands(rect: vec4<f32>, radii: vec4<f32>) -> vec4<f32> {
    let bands = fill_band_pair(rect, radii);
    return select(bands.down, bands.across, rect_area(bands.across) >= rect_area(bands.down));
}

struct BandPair {
    across: vec4<f32>,
    down: vec4<f32>,
}

// Both of the bands `fill_bands` chooses between.
fn fill_band_pair(rect: vec4<f32>, radii: vec4<f32>) -> BandPair {
    let right = rect.x + rect.z;
    let bottom = rect.y + rect.w;
    let across = vec4<f32>(
        rect.x + max(radii.x, radii.z) + 0.5,
        rect.y + 0.5,
        right - max(radii.y, radii.w) - 0.5,
        bottom - 0.5,
    );
    let down = vec4<f32>(
        rect.x + 0.5,
        rect.y + max(radii.x, radii.y) + 0.5,
        right - 0.5,
        bottom - max(radii.z, radii.w) - 0.5,
    );
    return BandPair(across, down);
}

fn rect_area(edges: vec4<f32>) -> f32 {
    return max(edges.z - edges.x, 0.0) * max(edges.w - edges.y, 0.0);
}

// A part of a fill where coverage is exactly 1: the larger of its bands (see
// `fill_bands`) and the rect inset past every corner's arc, which keeps half
// of a circle's quad and most of a small rounded square, whose bands are
// empty. A corner of radius r leaves its pixels at full coverage up to
// r - 0.5 from its centre, where the inset rect's corner sits. A fill carries
// it in `arc_params`, which only arcs use, so it costs no varying vector of
// its own; on a tiling GPU every vector is written and read back per vertex,
// and a scene of many small shapes pays for it whether or not any pixel lies
// inside.
fn fill_interior(rect: vec4<f32>, radii: vec4<f32>) -> vec4<f32> {
    return larger_rect(fill_bands(rect, radii), fill_arc_inset(rect, radii));
}

// The rect `fill_interior` insets past every corner's arc.
fn fill_arc_inset(rect: vec4<f32>, radii: vec4<f32>) -> vec4<f32> {
    let arc = max(radii - (radii - 0.5) * INV_SQRT2, vec4<f32>(0.5)) + ARC_INSET_SLACK;
    return vec4<f32>(
        rect.x + max(arc.x, arc.z),
        rect.y + max(arc.x, arc.y),
        rect.x + rect.z - max(arc.y, arc.w),
        rect.y + rect.w - max(arc.z, arc.w),
    );
}

// How far past the exact inset the inset rect stays, so rounding at its
// corner never leaves a pixel just short of full coverage.
const ARC_INSET_SLACK: f32 = 0.015625;

fn linear_gradient_line(params: vec4<f32>, rect: vec4<f32>, canonicalize: bool) -> vec4<f32> {
    return device_coordinates(resolve_gradient_points(rect.xyxy, rect.zwzw, params), canonicalize);
}

// A linear gradient between two stops at a vertex: the stops' colours and
// where the vertex lies between them, 0 at the first and 1 at the last.
struct GradientRamp {
    first: vec4<f32>,
    last: vec4<f32>,
    t: f32,
}

fn vertex_gradient_ramp(
    record: ShapeRecord,
    rect: vec4<f32>,
    canonicalize: bool,
    scale: f32,
    position: vec2<f32>,
) -> GradientRamp {
    let brush = brush_at(record.brush - 1u);
    let line = linear_gradient_line(brush.params * scale, rect, canonicalize);
    let dir = line.zw - line.xy;
    let t = dot(position - line.xy, dir) / max(dot(dir, dir), 0.00001);
    let first = gradient_stop_at(brush.stop_start);
    let last = gradient_stop_at(brush.stop_start + 1u);
    let span = max(last.position.x - first.position.x, 0.00001);
    return GradientRamp(first.color, last.color, (t - first.position.x) / span);
}

fn vertex_gradient_color(record: ShapeRecord, rect: vec4<f32>, geometry: RecordGeometry, position: vec2<f32>) -> vec4<f32> {
    let ramp = vertex_gradient_ramp(record, rect, geometry.canonicalize, geometry.scale, position);
    return mix(ramp.first, ramp.last, ramp.t);
}

// The rect a slice of a path fill resolves its brush against: the one it
// carries in its radii, the same for every slice of the fill.
fn slice_brush_rect(record: ShapeRecord) -> vec4<f32> {
    let scale = placement.root_scale;
    return vec4<f32>((record.radii.xy + placement.offset) * scale, record.radii.zw * scale);
}

fn shape_output(
    record: ShapeRecord,
    geometry: RecordGeometry,
    position: vec2<f32>,
    past: bool,
) -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = clip_position(position);
    if (past) {
        return output;
    }
    output.color = paint(record.color);
    output.world_pos = vec4<f32>(position, position - placement.dither_origin);
    output.rect = geometry.rect;
    let scale = geometry.scale;
    let kind = record.flags & 3u;
    let stroked = DRAWS_STROKES & ((record.flags & RECORD_STROKED) != 0u);
    let line_cap = (record.flags >> RECORD_CAP_SHIFT) & 3u;
    let trapezoid = (DRAWS_LINES & (kind == RECORD_KIND_LINE)) & is_trapezoid(line_cap);

    if (trapezoid) {
        let frame = trapezoid_frame(record);
        let open = (record.flags >> RECORD_JOIN_SHIFT) & 3u;
        let lengths = trapezoid_lengths(frame);
        output.arc_params = vec4<f32>(frame.sides, frame.top);
        output.radii = vec4<f32>(frame.bottom, lengths);
        output.stroke_params = vec4<f32>(
            0.0,
            f32(SHAPE_KIND_LINE | (TRAPEZOID_CAP << 2u) | (open << 4u)),
            0.0,
            0.0,
        );
        // The bands test discards outside `rect`: every pixel with nonzero
        // coverage lies within `BAND_MARGIN` of the slice's corners.
        let low = vec2<f32>(frame.sides.x - BAND_MARGIN, min(frame.top.x, frame.top.y) - BAND_MARGIN);
        let high = vec2<f32>(
            frame.sides.y + BAND_MARGIN,
            max(frame.bottom.x, frame.bottom.y) + BAND_MARGIN,
        );
        output.rect = vec4<f32>(low, high - low);
    } else if (DRAWS_SEGMENTS & (kind == RECORD_KIND_LINE)) {
        let line = line_frame(record);
        let cap = line_cap;
        output.radii = vec4<f32>(0.0);
        output.stroke_params = vec4<f32>(
            line.half_width,
            f32(SHAPE_KIND_LINE | (cap << 2u)),
            line.half_length,
            0.0,
        );
        output.arc_params = vec4<f32>(line.center, line.direction);
        // The bands test discards outside `rect`: give it the stroke's
        // bounds, as `LineGeometry::bounds` takes them, since a level or
        // upright segment's own box has no area.
        let cap_reach = select(line.half_width, 0.0, cap == STROKE_CAP_BUTT);
        let along = abs(line.direction);
        var reach = along * cap_reach + along.yx * line.half_width;
        if (cap == STROKE_CAP_ROUND) {
            reach = vec2<f32>(line.half_width);
        }
        reach += vec2<f32>(BAND_MARGIN);
        let start = line.center - line.direction * line.half_length;
        let end = line.center + line.direction * line.half_length;
        let low = min(start, end) - reach;
        output.rect = vec4<f32>(low, max(start, end) + reach - low);
    } else if (DRAWS_ARCS & (kind == RECORD_KIND_ARC)) {
        output.radii = geometry.trig;
        let cap = (record.flags >> RECORD_BAND_CAP_SHIFT) & 3u;
        output.stroke_params = vec4<f32>(
            0.0,
            f32(SHAPE_KIND_ARC | (cap << 2u)),
            record.arc_geometry.w * scale,
            record.arc_geometry.z * scale,
        );
        output.arc_params = vec4<f32>(
            (record.arc_geometry.x + placement.offset.x) * scale,
            (record.arc_geometry.y + placement.offset.y) * scale,
            record.arc_normalized.x,
            record.arc_normalized.y,
        );
    } else {
        if (kind == RECORD_KIND_ROUND_RECT) {
            output.radii = resolved_radii(record, scale);
        } else {
            output.radii = vec4<f32>(0.0);
        }
        if (stroked) {
            let cap = (record.flags >> RECORD_CAP_SHIFT) & 3u;
            let join = (record.flags >> RECORD_JOIN_SHIFT) & 3u;
            output.stroke_params = vec4<f32>(
                max(record.stroke_width, 0.0) * scale,
                f32(SHAPE_KIND_STROKE | (cap << 2u) | (join << 4u)),
                0.0,
                0.0,
            );
        } else {
            output.stroke_params = vec4<f32>(0.0);
        }
        if (SHAPE_INTERIOR & !stroked) {
            output.arc_params = fill_interior(geometry.rect, output.radii);
        } else {
            output.arc_params = vec4<f32>(0.0);
        }
    }
    if ((SHAPE_TURNS == TURNS_MIXED) & placement_turned()) {
        output.stroke_params.y = f32(u32(output.stroke_params.y) | SHAPE_FLAG_TURNED);
    }

    let clipped = SHAPE_CLIPPED & ((placement.flags & PLACEMENT_CLIPPED) != 0u);
    if (clipped) {
        output.clip_rect = placement.clip;
    } else {
        output.clip_rect = vec4<f32>(0.0);
    }

    output.gradient_params = vec4<f32>(0.0);
    output.brush = vec4<u32>(0u);
    let brush_rect = select(geometry.rect, slice_brush_rect(record), trapezoid);
    if (!SHAPE_SOLID & (record.brush != 0u)) {
        let brush = brush_at(record.brush - 1u);
        let rect = brush_rect;
        let canonicalize = geometry.canonicalize;
        let params = brush.params * scale;
        if (brush.kind == BRUSH_LINEAR) {
            output.gradient_params = linear_gradient_line(params, rect, canonicalize);
        } else {
            // A radial gradient's centre and radius, or a sweep's centre.
            let center = device_coordinates((rect.xy + params.xy).xyxy, canonicalize).xy;
            let radius = select(0.0, max(params.z, 1.1920929e-7), brush.kind == BRUSH_RADIAL);
            output.gradient_params = vec4<f32>(center, radius, 0.0);
        }
        output.brush = vec4<u32>(
            brush.kind | (brush.stop_count << BRUSH_COUNT_SHIFT),
            brush.stop_start,
            0u,
            brush.tile_mode,
        );
        let stops = load_inline_gradient_stops(brush.stop_start, brush.stop_count);
        output.stop_offsets = stops.offsets;
        output.stop_color0 = stops.color0;
        output.stop_color1 = stops.color1;
        output.stop_color2 = stops.color2;
        output.stop_color3 = stops.color3;
    } else if (SHAPE_DITHER) {
        if ((record.flags & RECORD_VERTEX_GRADIENT) != 0u) {
            output.color = vertex_gradient_color(record, brush_rect, geometry, position);
        } else {
            output.world_pos = vec4<f32>(position, vec2<f32>(UNDITHERED));
        }
    }
    if (SHAPE_ROUNDED_CLIP & clipped) {
        output.brush.z = bitcast<u32>(placement.clip_radius);
    }
    return output;
}

// Six vertices at one point: nothing rasterizes.
fn collapsed() -> VertexOutput {
    var output: VertexOutput;
    output.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    return output;
}

// Vertex stage
//
fn record_vertex(record: ShapeRecord, local: u32) -> VertexOutput {
    placement = record_placement(record);
    if ((DRAWS_ARCS | DRAWS_LINES) & ((record.flags & RECORD_ARC_DEGENERATE) != 0u)) {
        return collapsed();
    }
    let geometry = record_geometry(record);
    // A vertex past the record's own (`past`) sits at the device position
    // of its last one, so nothing rasterizes between them. Each corner
    // function is called from one site, its last corner standing in for
    // the vertices past it: Mali's compiler expands every call.
    var position: vec2<f32>;
    var past: bool;
    let line_cap = (record.flags >> RECORD_CAP_SHIFT) & 3u;
    if ((DRAWS_LINES & ((record.flags & 3u) == RECORD_KIND_LINE)) & is_trapezoid(line_cap)) {
        let frame = trapezoid_frame(record);
        position = trapezoid_corner(
            frame,
            trapezoid_lengths(frame),
            (record.flags >> RECORD_JOIN_SHIFT) & 3u,
            placement_turned(),
            min(local, 3u),
        );
        past = local >= 4u;
    } else if (DRAWS_SEGMENTS & ((record.flags & 3u) == RECORD_KIND_LINE)) {
        position = line_corner(line_frame(record), line_cap, min(local, 3u));
        past = local >= 4u;
    } else if (DRAWS_BANDS & ((record.flags & RECORD_ARC_BANDED) != 0u)) {
        let segments = 1u << ((record.flags >> RECORD_BAND_CLASS_SHIFT) & RECORD_BAND_CLASS_MASK);
        let last = min(local, segments * 2u + 1u);
        position = band_position(record, geometry.trig, last >> 1u, last & 1u, segments);
        past = local >= segments * 2u + 2u;
    } else if ((record.flags & RECORD_FRAMED) != 0u) {
        // Boundary b of the strip sits at corner b & 3, clockwise from the
        // top left: vertex 2b on the hidden part, 2b + 1 on the rect. The
        // fragment stage shades the rect as ever, so each pixel that the
        // strip covers takes the colour that the whole quad gave it.
        let outer = vec4<f32>(geometry.rect.xy, geometry.rect.xy + geometry.rect.zw);
        let hole = clamp(record.arc_geometry, outer.xyxy, outer.zwzw);
        let last = min(local, 9u);
        let corner = (last >> 1u) & 3u;
        let edges = select(hole, outer, (last & 1u) == 1u);
        position = vec2<f32>(
            select(edges.x, edges.z, (corner == 1u) | (corner == 2u)),
            select(edges.y, edges.w, corner >= 2u),
        );
        past = local >= 10u;
    } else {
        past = local >= 4u;
        let uv = vec2<f32>(f32(local >> 1u), f32(local & 1u));
        let margin = select(0.0, BAND_MARGIN, placement_turned() & !past);
        position = select(
            geometry.rect.xy - margin + uv * (geometry.rect.zw + 2.0 * margin),
            geometry.rect.xy + geometry.rect.zw,
            past,
        );
    }
    return shape_output(record, geometry, position, past);
}

fn clip_position(drawn: vec2<f32>) -> vec4<f32> {
    var position = drawn;
    if (placement_turned()) {
        position = vec2<f32>(
            placement.transform.x * position.x + placement.transform.y * position.y,
            placement.transform.z * position.x + placement.transform.w * position.y,
        ) + placement.translation;
    }
    let x = ((position.x - uniforms.viewport_offset.x) / uniforms.viewport.x) * 2.0 - 1.0;
    let y = 1.0 - ((position.y - uniforms.viewport_offset.y) / uniforms.viewport.y) * 2.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// The segment device position a fragment shades: its target position, or
// under a turn the position before it, interpolated from the vertices; a
// turn is affine, so that is exact.
fn segment_position(fragment_position: vec2<f32>, world_pos: vec2<f32>, turned: bool) -> vec2<f32> {
    if (!turned) {
        return fragment_position + uniforms.viewport_offset;
    }
    return world_pos;
}

// Whether the record whose packed stroke flags are `stroke_flags` is turned.
fn turned_by(stroke_flags: f32) -> bool {
    return (SHAPE_TURNS == TURNS_ALL)
        | ((SHAPE_TURNS == TURNS_MIXED)
            & ((u32(max(stroke_flags, 0.0)) & SHAPE_FLAG_TURNED) != 0u));
}

// The vertex output a fragment shades, set once by its entry point. The
// helpers read it here rather than take it by value: a Mali driver expands
// every call and copies every struct passed by value, the full output being
// fifteen vectors.
var<private> frag: VertexOutput;

// Depth steps one record apart: 2^-20, a whole number of ulps below 1, so
// every record's depth is exact and interpolation cannot reorder two.
const DEPTH_STEP: f32 = 1.0 / 65535.0;

// The depth of the record at `instance`: its place in the pass's draw
// order, counted from the batch's first record in `uniforms.reserved.x` and
// past the places its placement skips, nearer for later records and a step
// nearer than the cleared far plane. `placement` is the record's.
// Records past the 2^20 the range holds sit on the near plane: they pass
// every test, so they paint in order, and never occlude.
fn record_depth(instance: u32) -> f32 {
    return max(1.0 - (uniforms.reserved.x + placement.depth_skip + f32(instance) + 1.0) * DEPTH_STEP, 0.0);
}

// Every record writes its depth, in a pass with a depth buffer or without
// one: a pipeline either way then runs one shader, which a driver compiles
// once, and the position shader stays bound by its loads.
fn placed_record_vertex(record: ShapeRecord, local: u32, instance: u32) -> VertexOutput {
    var output = record_vertex(record, local);
    output.clip_position.z = record_depth(instance);
    return output;
}

@vertex
fn vs_record(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> VertexOutput {
    let record = shape_record(input);
    return placed_record_vertex(record, vertex_idx, instance);
}

@vertex
fn vs_record_solid(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> SolidOutput {
    let record = shape_record(input);
    return solid_output(placed_record_vertex(record, vertex_idx, instance));
}

@vertex
fn vs_record_plain_fill(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> PlainFillOutput {
    let record = shape_record(input);
    return plain_fill_output(placed_record_vertex(record, vertex_idx, instance));
}

@vertex
fn vs_record_clipped_fill(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> ClippedFillOutput {
    let record = shape_record(input);
    return clipped_fill_output(placed_record_vertex(record, vertex_idx, instance));
}

@vertex
fn vs_record_rounded_fill(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> RoundedFillOutput {
    let record = shape_record(input);
    return rounded_fill_output(placed_record_vertex(record, vertex_idx, instance));
}

@vertex
fn vs_record_rounded_stroke(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> RoundedStrokeOutput {
    let record = shape_record(input);
    return rounded_stroke_output(placed_record_vertex(record, vertex_idx, instance));
}

@vertex
fn vs_record_dithered_fill(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> DitheredFillOutput {
    let record = shape_record(input);
    return dithered_fill_output(placed_record_vertex(record, vertex_idx, instance));
}

fn flat_slice_vertex(record: ShapeRecord, local: u32, instance: u32) -> FlatSlice {
    placement = record_placement(record);
    var out: FlatSlice;
    if ((record.flags & RECORD_ARC_DEGENERATE) != 0u) {
        out.slice.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }
    let frame = trapezoid_frame(record);
    let open = (record.flags >> RECORD_JOIN_SHIFT) & 3u;
    let lengths = trapezoid_lengths(frame);
    let position = trapezoid_corner(frame, lengths, open, placement_turned(), min(local, 3u));
    var clip_pos = clip_position(position);
    clip_pos.z = record_depth(instance);
    out.slice.clip_position = clip_pos;
    out.position = position;
    if (local >= 4u) {
        return out;
    }
    let signs = select(
        vec2<f32>(1.0),
        vec2<f32>(-1.0),
        vec2<bool>((open & 1u) != 0u, (open & 2u) != 0u),
    );
    let clip_rect = select(
        vec4<f32>(0.0),
        placement.clip,
        SHAPE_CLIPPED & ((placement.flags & PLACEMENT_CLIPPED) != 0u),
    );
    out.slice.color = paint(record.color);
    out.slice.edges = vec4<f32>(frame.sides, frame.top);
    out.slice.bottom = vec4<f32>(frame.bottom, lengths * signs);
    out.slice.clip_rect = clip_rect;
    return out;
}

// Two neighbours among the upright sides of a path's slices, which bound a
// slice unless the first ends its slices.
struct SliceSides {
    @location(0) near: vec4<u32>,
    @location(1) far: vec4<u32>,
}

const SIDE_PATH_MASK: u32 = 0x0FFFFFFFu;
const SIDE_OPEN_SHIFT: u32 = 28u;
const SIDE_ENDS: u32 = 0x40000000u;

// A slice as a record, and the instance of its path among the records.
struct PathSlice {
    record: ShapeRecord,
    instance: u32,
}

// What the slices of a path share.
struct PathFill {
    // The brush, the flags, the placement and the instance.
    words: vec4<u32>,
    color: vec4<u32>,
    brush_rect: vec4<u32>,
}

// The fill of the path that a side names: a row of the brush table, or in a
// stored run the path's record, whose columns stand behind the brushes.
fn path_fill(path: u32) -> PathFill {
    if (SHAPE_TIER == TIER_STORE) {
        let columns = vec2<u32>(uniforms.record_columns);
        let body = columns.x + path * 4u;
        let words = brush_words[body + 2u];
        return PathFill(
            vec4<u32>(words.z, words.y, 0u, path),
            brush_words[body + 1u],
            brush_words[columns.y + path * 2u],
        );
    }
    let row = path * 3u;
    return PathFill(brush_words[row], brush_words[row + 1u], brush_words[row + 2u]);
}

// The slice between two sides.
fn path_slice(input: SliceSides) -> PathSlice {
    let fill = path_fill(input.near.w & SIDE_PATH_MASK);
    let open = ((input.near.w >> SIDE_OPEN_SHIFT) & 3u) << RECORD_JOIN_SHIFT;
    let ends = select(0u, RECORD_ARC_DEGENERATE, (input.near.w & SIDE_ENDS) != 0u);
    let near = bitcast<vec3<f32>>(input.near.xyz);
    let far = bitcast<vec3<f32>>(input.far.xyz);
    return PathSlice(
        ShapeRecord(
            vec4<f32>(0.0),
            bitcast<vec4<f32>>(fill.brush_rect),
            bitcast<vec4<f32>>(fill.color),
            0.0,
            fill.words.y | open | ends,
            fill.words.x,
            fill.words.z,
            vec4<f32>(near.y, far.y, near.z, far.z),
            vec4<f32>(near.x, far.x, 0.0, 0.0),
        ),
        fill.words.w,
    );
}

@vertex
fn vs_side(@builtin(vertex_index) vertex_idx: u32, input: SliceSides) -> VertexOutput {
    let slice = path_slice(input);
    return placed_record_vertex(slice.record, vertex_idx, slice.instance);
}

@vertex
fn vs_side_solid(@builtin(vertex_index) vertex_idx: u32, input: SliceSides) -> SolidOutput {
    let slice = path_slice(input);
    return solid_output(placed_record_vertex(slice.record, vertex_idx, slice.instance));
}

@vertex
fn vs_side_slice(@builtin(vertex_index) vertex_idx: u32, input: SliceSides) -> SliceOutput {
    let slice = path_slice(input);
    return flat_slice_vertex(slice.record, vertex_idx, slice.instance).slice;
}

@vertex
fn vs_side_gradient_slice(
    @builtin(vertex_index) vertex_idx: u32,
    input: SliceSides,
) -> GradientSliceOutput {
    let slice = path_slice(input);
    return gradient_slice_vertex(slice.record, vertex_idx, slice.instance);
}

@vertex
fn vs_side_rounded_slice(
    @builtin(vertex_index) vertex_idx: u32,
    input: SliceSides,
) -> RoundedSliceOutput {
    let of_path = path_slice(input);
    let slice = gradient_slice_vertex(of_path.record, vertex_idx, of_path.instance);
    let clipped = (placement.flags & PLACEMENT_CLIPPED) != 0u;
    let clip = CornerClip(
        slice.clip_rect.xy + slice.clip_rect.zw * 0.5,
        slice.clip_rect.zw * 0.5,
        max(placement.clip_radius, 0.5),
    );
    var output: RoundedSliceOutput;
    output.clip_position = slice.clip_position;
    output.color = slice.color;
    output.edges = slice.edges;
    output.bottom = slice.bottom;
    output.clip_rect = slice.clip_rect;
    output.color_end = slice.color_end;
    output.ramp = slice.ramp;
    output.interior = slice_interior(slice.edges, slice.bottom, clip, clipped);
    if (clipped & clip_cuts_slice(slice.edges, slice.bottom.xy, clip)) {
        output.clip_radius = placement.clip_radius;
    }
    return output;
}

// A rounded clip by its centre, with a radius of half a pixel at least, which
// keeps the pixels that its edges cut off its corners' rule.
struct CornerClip {
    center: vec2<f32>,
    half_size: vec2<f32>,
    radius: f32,
}

// How far up and down from the clip's centre the clip leaves every pixel
// whole whose centre lies at most `across` beside it; negative where it
// leaves none.
fn clip_whole_height(clip: CornerClip, across: f32) -> f32 {
    let corner = clip.half_size - clip.radius;
    let inset = clip.radius - 0.5;
    let past = max(across - corner.x, 0.0);
    return select(corner.y + sqrt(max(inset * inset - past * past, 0.0)), -1.0, past > inset);
}

fn clip_cuts_slice(edges: vec4<f32>, bottom: vec2<f32>, clip: CornerClip) -> bool {
    let first = vec2<f32>(edges.x, min(edges.z, edges.w)) - clip.center;
    let last = vec2<f32>(edges.y, max(bottom.x, bottom.y)) - clip.center;
    let reach = max(abs(first), abs(last)) + vec2<f32>(BAND_MARGIN);
    return reach.y > clip_whole_height(clip, reach.x);
}

// A rect of pixel centres that the slice covers whole: half a pixel inside
// its top and bottom and inside a side that is an edge of the path. Of the
// clip it takes the columns of the slice, or the square that its corners'
// arcs leave, whichever keeps more.
fn slice_interior(edges: vec4<f32>, bottom: vec4<f32>, clip: CornerClip, clipped: bool) -> vec4<f32> {
    let inset = select(vec2<f32>(0.0), vec2<f32>(0.5), bottom.zw < vec2<f32>(0.0));
    let whole = vec4<f32>(
        edges.x + inset.x,
        max(edges.z, edges.w) + 0.5,
        edges.y - inset.y,
        min(bottom.x, bottom.y) - 0.5,
    );
    if (!clipped) {
        return whole;
    }
    let sides = abs(whole.xz - clip.center.x);
    let across = max(sides.x, sides.y);
    let square = clip.half_size.x - clip.radius + (clip.radius - 0.5) * INV_SQRT2;
    return larger_rect(
        rect_overlap(whole, clip_whole_rect(clip, across)),
        rect_overlap(whole, clip_whole_rect(clip, square)),
    );
}

fn clip_whole_rect(clip: CornerClip, across: f32) -> vec4<f32> {
    let reach = vec2<f32>(across, clip_whole_height(clip, across) - ARC_INSET_SLACK);
    return vec4<f32>(clip.center - reach, clip.center + reach);
}

fn gradient_slice_vertex(record: ShapeRecord, vertex_idx: u32, instance: u32) -> GradientSliceOutput {
    let flat = flat_slice_vertex(record, vertex_idx, instance);
    let slice = flat.slice;
    if (SHAPE_DITHER & ((record.flags & RECORD_VERTEX_GRADIENT) != 0u)) {
        let ramp = vertex_gradient_ramp(
            record,
            slice_brush_rect(record),
            false,
            placement.root_scale,
            flat.position,
        );
        return GradientSliceOutput(
            slice.clip_position,
            ramp.first,
            slice.edges,
            slice.bottom,
            slice.clip_rect,
            ramp.last,
            vec3<f32>(flat.position - placement.dither_origin, ramp.t),
        );
    }
    // A solid slice joined into a vertex-gradient batch carries no brush.
    return GradientSliceOutput(
        slice.clip_position,
        slice.color,
        slice.edges,
        slice.bottom,
        slice.clip_rect,
        slice.color,
        vec3<f32>(vec2<f32>(UNDITHERED), 0.0),
    );
}

@vertex
fn vs_record_gradient_fill(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> GradientFillOutput {
    let record = shape_record(input);
    return gradient_fill_output(placed_record_vertex(record, vertex_idx, instance));
}

// The part of a solid, opaque fill every pixel of which the paint pass
// covers with exactly its colour: the fill's interior within its clip. A
// depth pre-pass draws it front to back, so what later records hide is
// never shaded.
struct InteriorOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

@vertex
fn vs_record_interior(
    @builtin(vertex_index) vertex_idx: u32,
    @builtin(instance_index) instance: u32,
    input: ShapeRecordInput,
) -> InteriorOutput {
    let record = shape_record(input);
    // A record with no opaque interior puts every vertex on one point, and
    // the vertices a banded draw instances past a quad's four sit on its
    // last corner, so neither rasterizes anything.
    var output: InteriorOutput;
    output.clip_position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    // Arcs and line records, segments and slices of path fills alike, have
    // no rect interior.
    let kind = record.flags & 3u;
    if (kind >= RECORD_KIND_ARC || (record.flags & RECORD_STROKED) != 0u || record.brush != 0u) {
        return output;
    }
    placement = record_placement(record);
    let depth = record_depth(instance);
    let color = paint(record.color);
    if (color.a < 1.0 || depth <= 0.0 || (placement.flags & PLACEMENT_ROUNDING_CUT) != 0u) {
        return output;
    }
    let geometry = record_geometry(record);
    let radii = select(vec4<f32>(0.0), resolved_radii(record, geometry.scale), kind == RECORD_KIND_ROUND_RECT);
    var interior = fill_interior(geometry.rect, radii);
    if ((placement.flags & PLACEMENT_CLIPPED) != 0u) {
        // A rounded clip keeps the interior to one of its bands, as
        // `rounded_fill_interior` does for the paint.
        let clip = placement.clip;
        let edges = vec4<f32>(clip.xy, clip.xy + clip.zw);
        let side = max(placement.clip_radius, 0.5);
        let rounded = placement.clip_radius > 0.0;
        let across = rect_overlap(interior, select(edges, edges + vec4<f32>(side, 0.5, -side, -0.5), rounded));
        let down = rect_overlap(interior, select(edges, edges + vec4<f32>(0.5, side, -0.5, -side), rounded));
        interior = larger_rect(across, down);
    }
    if (interior.z <= interior.x || interior.w <= interior.y) {
        return output;
    }
    let local = min(vertex_idx, 3u);
    let corner = vec2<f32>(f32(local >> 1u), f32(local & 1u));
    output.clip_position = clip_position(mix(interior.xy, interior.zw, corner));
    output.clip_position.z = depth;
    output.color = color;
    return output;
}

@fragment
fn fs_interior(input: InteriorOutput) -> @location(0) vec4<f32> {
    return input.color;
}

const FULL_TURN_TRIG: vec4<f32> = vec4<f32>(0.0, -1.0, 0.0, -1.0);

// A band's trig from its normalized start and sweep: the mid-angle sine and
// cosine and the half-sweep sine and cosine, with the full circle's
// sentinel. `cranpose_ui_graphics::arc_trig` mirrors it.
fn arc_trig(start: f32, sweep: f32) -> vec4<f32> {
    if (sweep >= TAU && start == 0.0) {
        return FULL_TURN_TRIG;
    }
    let half = clamp(sweep, 0.0, TAU) * 0.5;
    let mid = start + half;
    return vec4<f32>(sin(mid), cos(mid), max(sin(half), 0.0), cos(half));
}

fn arc_row(record: ShapeRecord) -> vec4<f32> {
    if (SHAPE_TRIG_FILLED) {
        return record.radii;
    }
    return arc_trig(record.arc_normalized.x, record.arc_normalized.y);
}

// A line record in device space: its midpoint, the unit direction from its
// start to its end, half its length and half its width. The record keeps
// its ends in `arc_geometry` and the direction and half length, in its own
// units, in `arc_normalized`.
struct LineFrame {
    center: vec2<f32>,
    direction: vec2<f32>,
    half_length: f32,
    half_width: f32,
}

fn line_frame(record: ShapeRecord) -> LineFrame {
    let scale = placement.root_scale;
    let start = (record.arc_geometry.xy + placement.offset) * scale;
    let end = (record.arc_geometry.zw + placement.offset) * scale;
    return LineFrame(
        (start + end) * 0.5,
        record.arc_normalized.xy,
        record.arc_normalized.z * scale,
        max(record.stroke_width, 0.0) * 0.5 * scale,
    );
}

// Corner `local` of a line's quad, oriented along it: past each end by the
// cap's reach, and to each side by half the width, each padded by the
// antialiasing margin. `local` walks the quad as a rect's does, the far end
// in its high bit and the left side in its low one.
fn line_corner(line: LineFrame, cap: u32, local: u32) -> vec2<f32> {
    let cap_reach = select(line.half_width, 0.0, cap == STROKE_CAP_BUTT);
    let reach = line.half_length + cap_reach + BAND_MARGIN;
    let side = line.half_width + BAND_MARGIN;
    let along = select(-reach, reach, (local >> 1u) == 1u);
    let across = select(-side, side, (local & 1u) == 1u);
    let normal = vec2<f32>(-line.direction.y, line.direction.x);
    return line.center + line.direction * along + normal * across;
}

// The share of the pixel at `p` a line covers, as `LineGeometry::coverage`
// takes it on the CPU: exact box coverage across the segment and along it,
// so a thin line keeps its weight at any sub-pixel offset; past a round
// cap's ends, the distance to its disc. `frame` is the centre and
// direction, `params` the half width and the half length in `z`.
fn line_coverage(p: vec2<f32>, frame: vec4<f32>, params: vec4<f32>, cap: u32) -> f32 {
    let d = p - frame.xy;
    let along = abs(dot(d, frame.zw));
    let across = abs(d.x * frame.w - d.y * frame.z);
    let half_width = params.x;
    let half_length = params.z;
    let across_coverage = clamp(half_width + 0.5 - across, 0.0, 1.0);
    if (cap == STROKE_CAP_ROUND) {
        if (along <= half_length) {
            return across_coverage;
        }
        let distance = length(vec2<f32>(along - half_length, across)) - half_width;
        return clamp(0.5 - distance, 0.0, 1.0);
    }
    let reach = half_length + select(0.0, half_width, cap == STROKE_CAP_SQUARE);
    return across_coverage * clamp(reach + 0.5 - along, 0.0, 1.0);
}

// A slice of a path fill in device space: its left and right sides, and
// its top and bottom edges' y at each. The record keeps the edges' y in
// `arc_geometry` and its sides in `arc_normalized`, in its own units.
struct TrapezoidFrame {
    sides: vec2<f32>,
    top: vec2<f32>,
    bottom: vec2<f32>,
}

// Narrower slices are measured as this wide, so no edge's slope divides by
// zero; the rasterizer gives such a slice few pixels or none.
const TRAPEZOID_MIN_WIDTH: f32 = 1.0e-6;

fn trapezoid_frame(record: ShapeRecord) -> TrapezoidFrame {
    let scale = placement.root_scale;
    return TrapezoidFrame(
        (record.arc_normalized.xy + placement.offset.x) * scale,
        (record.arc_geometry.xy + placement.offset.y) * scale,
        (record.arc_geometry.zw + placement.offset.y) * scale,
    );
}

fn trapezoid_lengths(frame: TrapezoidFrame) -> vec2<f32> {
    let width = max(frame.sides.y - frame.sides.x, TRAPEZOID_MIN_WIDTH);
    return vec2<f32>(
        length(vec2<f32>(width, frame.top.y - frame.top.x)),
        length(vec2<f32>(width, frame.bottom.y - frame.bottom.x)),
    );
}

// Corner `local` of a slice's quad, which walks it as a rect's quad does:
// the right side in its high bit and the bottom in its low one. Each edge
// is pushed out across itself by the antialiasing margin, and an open side
// out past itself, as every side of a turned slice is: a turned slice tests
// which pixels its shared sides own, while a flat one leaves that to the
// rasterizer, which gives a pixel on a shared side to one slice alone.
// Very narrow steep slices (such as slanted butt-cap slivers) pick the tighter
// axis-aligned bounding edge so `1 / width` cannot inflate the quad vertically.
fn trapezoid_corner(
    frame: TrapezoidFrame,
    lengths: vec2<f32>,
    open: u32,
    turned: bool,
    local: u32,
) -> vec2<f32> {
    let right = (local >> 1u) == 1u;
    let pad_l = select(0.0, BAND_MARGIN, turned | ((open & 1u) != 0u));
    let pad_r = select(0.0, BAND_MARGIN, turned | ((open & 2u) != 0u));
    let x = select(frame.sides.x - pad_l, frame.sides.y + pad_r, right);
    let width = max(frame.sides.y - frame.sides.x, TRAPEZOID_MIN_WIDTH);
    let inv_width = 1.0 / width;
    let rise = vec2<f32>(frame.top.y - frame.top.x, frame.bottom.y - frame.bottom.x);
    let reach = BAND_MARGIN * lengths * inv_width;
    let along_l = -pad_l * inv_width;
    let along_r = 1.0 + pad_r * inv_width;
    let top_l = frame.top.x + rise.x * along_l - reach.x;
    let top_r = frame.top.x + rise.x * along_r - reach.x;
    let top_box = min(frame.top.x, frame.top.y) - BAND_MARGIN;
    let top = select(select(top_l, top_r, right), top_box, (top_l + top_r) * 0.5 < top_box);
    let bot_l = frame.bottom.x + rise.y * along_l + reach.y;
    let bot_r = frame.bottom.x + rise.y * along_r + reach.y;
    let bot_box = max(frame.bottom.x, frame.bottom.y) + BAND_MARGIN;
    let bottom = select(select(bot_l, bot_r, right), bot_box, (bot_l + bot_r) * 0.5 > bot_box);
    return vec2<f32>(x, select(min(top, bottom), max(top, bottom), (local & 1u) == 1u));
}

// How far `p` lies inside a slice's edge from `a` to `b` of length
// `extent`, `side` 1 for a top edge and -1 for a bottom one: across the
// edge beside it, and from the nearer end past either end, so a steep edge
// does not shade the column past its end. `Trapezoid::coverage` on the CPU
// takes the same distances.
fn trapezoid_edge_distance(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, extent: f32, side: f32) -> f32 {
    let along = (b - a) * (1.0 / extent);
    let offset = p - a;
    let across = (offset.y * along.x - offset.x * along.y) * side;
    let t = dot(offset, along);
    if ((t < 0.0) | (t > extent)) {
        let past = select(p - b, offset, t < 0.0);
        return sign(across) * length(past);
    }
    return across;
}

// The share of the pixel at `p` a slice covers: half a pixel each way
// across its edges and its open sides. `edges` is its sides and top edge,
// `bottom` its bottom edge and the two edges' lengths, `open` which sides
// are open. A turned slice owns only the centres in its columns on a
// shared side.
fn trapezoid_coverage(p: vec2<f32>, edges: vec4<f32>, bottom: vec4<f32>, open: u32, turned: bool) -> f32 {
    let shared_left = (open & 1u) == 0u;
    let shared_right = (open & 2u) == 0u;
    if (turned & ((shared_left & (p.x < edges.x)) | (shared_right & (p.x >= edges.y)))) {
        return 0.0;
    }
    let below_top = trapezoid_edge_distance(p, edges.xz, edges.yw, bottom.z, 1.0);
    let above_bottom =
        trapezoid_edge_distance(p, vec2<f32>(edges.x, bottom.x), vec2<f32>(edges.y, bottom.y), bottom.w, -1.0);
    let band = clamp(below_top + 0.5, 0.0, 1.0) + clamp(above_bottom + 0.5, 0.0, 1.0) - 1.0;
    let sides = select(clamp(p.x - edges.x + 0.5, 0.0, 1.0), 1.0, shared_left)
        + select(clamp(edges.y - p.x + 0.5, 0.0, 1.0), 1.0, shared_right) - 1.0;
    return max(band, 0.0) * clamp(sides, 0.0, 1.0);
}

fn band_padded_range(mid: f32, ring_half: f32, start: f32, sweep: f32) -> vec2<f32> {
    let inner_padded = mid - ring_half;
    if (inner_padded <= 0.0) {
        return vec2<f32>(0.0, TAU);
    }
    let pad = ring_half / inner_padded + BAND_ANGULAR_PAD;
    let padded = sweep + pad + pad;
    if (padded < TAU) {
        return vec2<f32>(start - pad, padded);
    }
    return vec2<f32>(0.0, TAU);
}

fn band_position(
    record: ShapeRecord,
    trig: vec4<f32>,
    boundary: u32,
    side: u32,
    segments: u32,
) -> vec2<f32> {
    let scale = placement.root_scale;
    let center = (record.arc_geometry.xy + placement.offset) * scale;
    let inner = record.arc_geometry.z * scale;
    let outer = record.arc_geometry.w * scale;
    let mid = (outer + inner) * 0.5;
    let margin = BAND_MARGIN;
    let ring_half = max((outer - inner) * 0.5, 0.0) + margin;
    if (segments == 1u) {
        let half_width = mid * trig.z + ring_half;
        let cap = (record.flags >> RECORD_BAND_CAP_SHIFT) & 3u;
        let cap_width = (mid + ring_half) * trig.z + margin * trig.w;
        let width = select(half_width, min(half_width, cap_width), cap == STROKE_CAP_BUTT);
        let x = select(-width, width, boundary == 1u);
        let y = select(mid * trig.w - ring_half, mid + ring_half, side == 1u);
        let sin_mid = trig.x;
        let cos_mid = trig.y;
        return center + vec2<f32>(
            -sin_mid * x + cos_mid * y,
            cos_mid * x + sin_mid * y,
        );
    }
    let outer_padded = mid + ring_half;
    let inner_padded = max(mid - ring_half, 0.0);
    let range = band_padded_range(mid, ring_half, record.arc_normalized.x, record.arc_normalized.y);
    let step = range.y / f32(segments);
    if (step > BAND_MAX_STEP) {
        return center + vec2<f32>(
            select(-outer_padded, outer_padded, boundary >= 1u),
            select(-outer_padded, outer_padded, side == 1u),
        );
    }
    let outer_vertex = outer_padded / cos(step * 0.5);
    let radius = select(inner_padded, outer_vertex, side == 1u);
    let angle = range.x + step * f32(boundary);
    return center + vec2<f32>(cos(angle), sin(angle)) * radius;
}

// Fragment shader
//
// `stroke_params.y` packs three 2-bit fields and a flag:
//
//   bits 0-1  shape kind : 0 = fill, 1 = stroked rect/round-rect, 2 = arc band,
//                          3 = line, or a slice of a path fill
//   bits 2-3  stroke cap : 0 = butt, 1 = round, 2 = square   (arcs and lines);
//                          `TRAPEZOID_CAP` marks a slice
//   bits 4-5  stroke join: 0 = miter, 1 = round, 2 = bevel   (rects only);
//                          a slice's open sides, bit 4 its left and 5 its right
//   bit  6    turned     : `SHAPE_FLAG_TURNED`, under `TURNS_MIXED` only
//
// Angle convention for arcs: radians, 0 = +X, increasing CLOCKWISE on screen
// (y-down device space) — the same convention the sweep-gradient branch below
// gets from atan2(dy, dx).
const SHAPE_KIND_FILL: u32 = 0u;
const SHAPE_KIND_STROKE: u32 = 1u;
const SHAPE_KIND_ARC: u32 = 2u;
const SHAPE_KIND_LINE: u32 = 3u;
const TRAPEZOID_CAP: u32 = 3u;

// Pipeline constants a batch fixes when every record it draws agrees: the
// shape kind (-1 keeps the per-record ladder), whether every brush is solid,
// and whether any record carries a clip. A fixed value folds the branches
// the batch cannot take out of the program; the record data stays the same,
// so the general program and every specialised one shade one record alike.
// Declare each flag with a literal default rather than deriving it from
// another override because Safari 26.5 WebGPU fails derived override initializers.
override SHAPE_KIND_FIXED: i32 = -1;
override DRAWS_STROKES: bool = true;
override DRAWS_ARCS: bool = true;
// Line records are segments or slices of path fills; a pipeline compiles in
// the code of only those it draws.
override DRAWS_SEGMENTS: bool = true;
override DRAWS_TRAPEZOIDS: bool = true;
override DRAWS_LINES: bool = true;
override DRAWS_BANDS: bool = true;
override SHAPE_SOLID: bool = false;
// Whether a fill's interior is shaded apart, off for a solid batch and for
// one none of whose rounded fills has an interior big enough to repay the
// test.
override SHAPE_INTERIOR: bool = true;
override SHAPE_CLIPPED: bool = true;
// The pipeline draws records whose clip is a rounded rect: each fragment
// takes the clip's coverage, as the composite of a layer clipped to it
// masks the layer's surface.
override SHAPE_ROUNDED_CLIP: bool = false;
override SHAPE_FLAT: bool = false;
override SHAPE_DISCARD: bool = false;
override BRUSH_KIND_FIXED: i32 = -1;
override SHAPE_DITHER: bool = false;
const UNDITHERED: f32 = -1.0e30;

// Whether a line record whose cap bits are `cap` is a slice of a path fill.
fn is_trapezoid(cap: u32) -> bool {
    return DRAWS_TRAPEZOIDS & (!DRAWS_SEGMENTS | (cap == TRAPEZOID_CAP));
}

const STROKE_CAP_BUTT: u32 = 0u;
const STROKE_CAP_ROUND: u32 = 1u;
const STROKE_CAP_SQUARE: u32 = 2u;

const STROKE_JOIN_MITER: u32 = 0u;
const STROKE_JOIN_ROUND: u32 = 1u;
const STROKE_JOIN_BEVEL: u32 = 2u;

const TAU: f32 = 6.28318530717959;
const INV_SQRT2: f32 = 0.70710678118655;

fn sdf_rounded_rect(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    var radius = r.x;
    if (p.x > 0.0) {
        radius = r.y;
    }
    if (p.y > 0.0) {
        if (p.x > 0.0) {
            radius = r.w;
        } else {
            radius = r.z;
        }
    }
    let q = abs(p) - b + radius;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0, 0.0))) - radius;
}

// Signed distance to the outline of a rounded rect, stroked with a centered
// stroke of width `stroke_params.x`.
//
// `half_size` is the *inflated* quad the renderer emitted (geometry plus half
// the stroke width on every side), so the geometric box is recovered by
// shrinking it back. Modelling the stroke as "inside the outer offset, outside
// the inner offset" — rather than abs(sdf) - hw — is what makes the join style
// expressible: abs(sdf) - hw always produces a ROUND outer corner.
fn sdf_stroked_rounded_rect(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    half_width: f32,
    join: u32,
) -> f32 {
    let hw = max(half_width, 0.0);
    let hw2 = vec2<f32>(hw, hw);
    let geom = max(half_size - hw2, vec2<f32>(0.0, 0.0));

    // Round join: the true parallel offset of every corner, sharp ones
    // included, is an arc of radius `hw`.
    var outer_radii = radii + vec4<f32>(hw, hw, hw, hw);
    if (join != STROKE_JOIN_ROUND) {
        // Miter/bevel: a corner that is already rounded (radius > 0) has no
        // join at all and keeps the true offset; a square corner keeps a zero
        // radius so it stays square.
        outer_radii = outer_radii * step(vec4<f32>(0.0001, 0.0001, 0.0001, 0.0001), radii);
    }
    let inner_radii = max(radii - vec4<f32>(hw, hw, hw, hw), vec4<f32>(0.0, 0.0, 0.0, 0.0));

    let outer = sdf_rounded_rect(p, geom + hw2, outer_radii);
    let inner = sdf_rounded_rect(p, max(geom - hw2, vec2<f32>(0.0, 0.0)), inner_radii);
    var dist = max(outer, -inner);

    if (join == STROKE_JOIN_BEVEL) {
        // The bevel joins the ends of the two offset edges, which sit at
        // (geom.x + hw, geom.y) and (geom.x, geom.y + hw): the line
        // |x| + |y| = geom.x + geom.y + hw. Exact for square corners.
        //
        // For a corner whose radius is small but non-zero (radius < hw/sqrt(2))
        // this chamfer also shaves the rounded corner slightly — an
        // approximation, and a visually irrelevant one at that scale.
        let chamfer = (abs(p.x) + abs(p.y) - (geom.x + geom.y + hw)) * INV_SQRT2;
        dist = max(dist, chamfer);
    }
    return dist;
}

// Signed distance to a circular band (`inner`..`outer` radius) limited to an
// angular sweep — the shared shape behind stroked arcs and filled annular
// sectors.
//
// Built on the analytic arc SDF (Inigo Quilez's sdArc), which natively yields
// ROUND ends; butt and square ends come from clipping against the two radial
// half-planes.
//
// The two direction vectors are (sin, cos) of the sweep's midpoint angle and
// of the half sweep. They are constants of the shape, so they arrive with
// the record (`arc_row`) instead of this shader paying four transcendentals
// on every fragment — in an arc-heavy scene that is by far the largest ALU
// term of the whole pipeline.
fn sdf_arc_band(
    p: vec2<f32>,
    center: vec2<f32>,
    inner: f32,
    outer: f32,
    mid_sin_cos: vec2<f32>,
    half_sin_cos: vec2<f32>,
    cap: u32,
) -> f32 {
    let ra = (outer + inner) * 0.5;
    let rb = max((outer - inner) * 0.5, 0.0);

    // Rotate into the frame the arc SDF expects: the band straddles +Y and is
    // symmetric about it.
    let sm = mid_sin_cos.x;
    let cm = mid_sin_cos.y;
    let d = p - center;
    var q = vec2<f32>(-sm * d.x + cm * d.y, cm * d.x + sm * d.y);
    q.x = abs(q.x);

    let sc = half_sin_cos;

    var dist: f32;
    if (sc.y * q.x > sc.x * q.y) {
        dist = length(q - sc * ra) - rb;
    } else {
        dist = abs(length(q) - ra) - rb;
    }

    // Signed distance to the radial boundary plane, positive outside the wedge.
    // `sc` is unit length, so this is a true distance and antialiases cleanly.
    let plane = sc.y * q.x - sc.x * q.y;
    if (cap == STROKE_CAP_BUTT) {
        dist = max(dist, plane);
    } else if (cap == STROKE_CAP_SQUARE) {
        // Project the flat end half a stroke width along the tangent.
        dist = max(dist, plane - rb);
    }
    return dist;
}

struct GradientSample {
    t: f32,
    valid: bool,
}

fn remap_gradient_t(raw_t: f32, tile_mode: u32) -> GradientSample {
    if (tile_mode == 3u) {
        if (raw_t < 0.0 || raw_t > 1.0) {
            return GradientSample(0.0, false);
        }
        return GradientSample(raw_t, true);
    }
    if (tile_mode == 1u) {
        let wrapped = raw_t - floor(raw_t);
        return GradientSample(wrapped, true);
    }
    if (tile_mode == 2u) {
        let wrapped = raw_t - floor(raw_t / 2.0) * 2.0;
        if (wrapped <= 1.0) {
            return GradientSample(wrapped, true);
        }
        return GradientSample(2.0 - wrapped, true);
    }
    return GradientSample(clamp(raw_t, 0.0, 1.0), true);
}

// The ordered-dither offset Skia adds to a gradient, in output levels.
//
// Kept identical to `gradient_dither_offset` in `cranpose-render-common`,
// which carries the derivation and the tests; the CPU sampler bins by these
// same scene device coordinates, so the two backends dither a gradient the
// same way. `world_pos` rather than `@builtin(position)` for exactly that
// reason — on Android the two read the same pixel anyway. The coordinate is
// the device position relative to the record's dither origin (`world_pos.zw`):
// a subtree moving rigidly by whole pixels carries its pattern with it, and a
// record outside any motion anchor keeps the origin at zero, Skia's phase.
fn gradient_dither(device_pos: vec2<f32>) -> f32 {
    let x = u32(max(floor(device_pos.x), 0.0)) + 1u;
    let y = u32(max(floor(device_pos.y), 0.0)) + 1u;
    let m = ((y & 1u) << 3u) | ((x & 1u) << 2u) | (y & 2u) | ((x & 2u) >> 1u);
    return f32(m) * (1.0 / 16.0) - (15.0 / 32.0);
}

// Gradients of up to `INLINE_GRADIENT_STOPS` stops travel to the fragment
// stage as flat varyings, read once per vertex; longer ramps keep the
// per-fragment walk over `gradient_stops`. On a tiler the walk is several
// dynamically indexed uniform loads per fragment, which is what a full-screen
// three-stop radial cost on Mali (`CRANPOSE_UNIFORM_GRADIENT_STOPS` rewrites
// this to 0 and routes every gradient back through the walk; the parity test
// holds the two at zero differing bytes).
const INLINE_GRADIENT_STOPS: u32 = 4u;

struct InlineGradientStops {
    offsets: vec4<f32>,
    color0: vec4<f32>,
    color1: vec4<f32>,
    color2: vec4<f32>,
    color3: vec4<f32>,
}

fn load_inline_gradient_stops(gradient_start: u32, count: u32) -> InlineGradientStops {
    var stops: InlineGradientStops;
    if (count == 0u || count > INLINE_GRADIENT_STOPS) {
        return stops;
    }
    let first = gradient_stop_at(gradient_start);
    stops.offsets.x = first.position.x;
    stops.color0 = first.color;
    if (count > 1u) {
        let second = gradient_stop_at(gradient_start + 1u);
        stops.offsets.y = second.position.x;
        stops.color1 = second.color;
    }
    if (count > 2u) {
        let third = gradient_stop_at(gradient_start + 2u);
        stops.offsets.z = third.position.x;
        stops.color2 = third.color;
    }
    if (count > 3u) {
        let fourth = gradient_stop_at(gradient_start + 3u);
        stops.offsets.w = fourth.position.x;
        stops.color3 = fourth.color;
    }
    return stops;
}

fn gradient_segment(
    from_offset: f32,
    from_color: vec4<f32>,
    to_offset: f32,
    to_color: vec4<f32>,
    clamped: f32,
) -> vec4<f32> {
    let denom = max(to_offset - from_offset, 0.00001);
    let local_t = clamp((clamped - from_offset) / denom, 0.0, 1.0);
    return mix(from_color, to_color, local_t);
}

fn sample_inline_gradient(count: u32, t: f32) -> vec4<f32> {
    let offsets = frag.stop_offsets;
    let clamped = clamp(t, 0.0, 1.0);
    if ((count == 1u) | (clamped <= offsets.x)) {
        return frag.stop_color0;
    }
    // The two stops `clamped` falls between, blended at one call site.
    var from_offset = offsets.x;
    var from_color = frag.stop_color0;
    var to_offset = offsets.y;
    var to_color = frag.stop_color1;
    if (clamped > offsets.y) {
        if (count == 2u) {
            return frag.stop_color1;
        }
        from_offset = offsets.y;
        from_color = frag.stop_color1;
        to_offset = offsets.z;
        to_color = frag.stop_color2;
        if (clamped > offsets.z) {
            if ((count == 3u) | (clamped > offsets.w)) {
                return select(frag.stop_color3, frag.stop_color2, count == 3u);
            }
            from_offset = offsets.z;
            from_color = frag.stop_color2;
            to_offset = offsets.w;
            to_color = frag.stop_color3;
        }
    }
    return gradient_segment(from_offset, from_color, to_offset, to_color, clamped);
}

fn gradient_color(t: f32) -> vec4<f32> {
    let count = frag.brush.x >> BRUSH_COUNT_SHIFT;
    if (count > 0u && count <= INLINE_GRADIENT_STOPS) {
        return sample_inline_gradient(count, t);
    }
    return sample_gradient(frag.brush.y, count, t);
}

fn sample_gradient(gradient_start: u32, count: u32, t: f32) -> vec4<f32> {
    if (count == 0u) {
        return vec4<f32>(0.0);
    }
    if (count == 1u) {
        return gradient_stop_at(gradient_start).color;
    }

    let clamped = clamp(t, 0.0, 1.0);
    let first = gradient_stop_at(gradient_start);
    if (clamped <= first.position.x) {
        return first.color;
    }

    var i: u32 = 0u;
    loop {
        if (i + 1u >= count) {
            break;
        }
        let current = gradient_stop_at(gradient_start + i);
        let next = gradient_stop_at(gradient_start + i + 1u);
        if (clamped <= next.position.x) {
            return gradient_segment(
                current.position.x, current.color, next.position.x, next.color, clamped,
            );
        }
        i = i + 1u;
    }

    return gradient_stop_at(gradient_start + count - 1u).color;
}

/// The coverage half of a shape fragment: the clip test, the shape-kind
/// ladder down to an alpha, and the two discards that end a fragment before
/// anything is shaded.
///
/// One function for every specialisation, so the arithmetic exists once. An
/// earlier solid-only entry duplicated it line for line on the argument that
/// identical source in the same order makes the compiler emit identical
/// instructions; on Vulkan it did not, and the parity test measured three
/// pixels apart by up to 2/255 (the macOS CI runner, on Metal, saw none of
/// it). The pipeline constants fold branches; they never copy code.
fn shape_coverage_alpha(rect_pos: vec2<f32>, turned: bool) -> f32 {
    let alpha = shape_record_coverage(rect_pos, turned);
    let clip_radius = bitcast<f32>(frag.brush.z);
    if (!SHAPE_ROUNDED_CLIP | (clip_radius <= 0.0)) {
        return alpha;
    }
    // The same coverage the blit's mask takes of a rounded clip.
    let half_size = frag.clip_rect.zw * 0.5;
    let local_pos = rect_pos - (frag.clip_rect.xy + half_size);
    let coverage = alpha * clip_coverage(local_pos, half_size, clip_radius);
    if (coverage < 0.001) {
        discard;
    }
    return coverage;
}

// The share of the pixel at `local_pos` from the centre of a rounded clip
// that the clip leaves.
fn clip_coverage(local_pos: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    return 1.0 - smoothstep(-0.5, 0.5, sdf_rounded_rect(local_pos, half_size, vec4<f32>(radius)));
}

fn shape_record_coverage(rect_pos: vec2<f32>, turned: bool) -> f32 {
    if (SHAPE_DISCARD) {
        discard;
    }
    // Apply clipping: if clip_rect has non-zero size, clip to it
    let clip_w = frag.clip_rect.z;
    let clip_h = frag.clip_rect.w;
    if (SHAPE_CLIPPED & (clip_w > 0.0 && clip_h > 0.0)) {
        let clip_left = frag.clip_rect.x;
        let clip_top = frag.clip_rect.y;
        let clip_right = clip_left + clip_w;
        let clip_bottom = clip_top + clip_h;

        // The fragment's own position, not the interpolated one: a flat
        // pipeline reads it from the fragment coordinate, which saves the
        // fragment a varying vector, and a turned one reads the same vector.
        if (rect_pos.x < clip_left || rect_pos.x > clip_right ||
            rect_pos.y < clip_top || rect_pos.y > clip_bottom) {
            discard;
        }
    }
    if (SHAPE_FLAT) {
        return 1.0;
    }
    // Packed stroke/arc flags (see the ShapeData comment). Fills leave
    // stroke_params zeroed, so kind 0 keeps the original code path byte for
    // byte — and, crucially, stroked and arc shapes stay on this same pipeline
    // and blend state, so they batch together with fills instead of splitting
    // the batch.
    let flags = u32(max(frag.stroke_params.y, 0.0));
    let shape_kind = select(flags & 3u, u32(max(SHAPE_KIND_FIXED, 0)), SHAPE_KIND_FIXED >= 0);
    let interior = frag.arc_params;
    if (SHAPE_INTERIOR & (shape_kind == SHAPE_KIND_FILL &&
        rect_pos.x >= interior.x && rect_pos.x <= interior.z &&
        rect_pos.y >= interior.y && rect_pos.y <= interior.w)) {
        return 1.0;
    }

    if (SHAPE_BANDS & !turned) {
        if (rect_pos.x < frag.rect.x || rect_pos.x > frag.rect.x + frag.rect.z ||
            rect_pos.y < frag.rect.y || rect_pos.y > frag.rect.y + frag.rect.w) {
            discard;
        }
    }

    let rect_center = frag.rect.xy + frag.rect.zw * 0.5;
    let half_size = frag.rect.zw * 0.5;
    let local_pos = rect_pos - rect_center;

    let stroke_cap = (flags >> 2u) & 3u;
    let stroke_join = (flags >> 4u) & 3u;

    let has_radii = (frag.radii[0] > 0.0 || frag.radii[1] > 0.0 ||
                     frag.radii[2] > 0.0 || frag.radii[3] > 0.0);
    var alpha: f32;
    if ((DRAWS_LINES & (shape_kind == SHAPE_KIND_LINE)) & is_trapezoid(stroke_cap)) {
        alpha = trapezoid_coverage(
            rect_pos,
            frag.arc_params,
            frag.radii,
            stroke_join,
            turned,
        );
    } else if (DRAWS_SEGMENTS & (shape_kind == SHAPE_KIND_LINE)) {
        alpha = line_coverage(rect_pos, frag.arc_params, frag.stroke_params, stroke_cap);
    } else if (DRAWS_ARCS & (shape_kind == SHAPE_KIND_ARC)) {
        // Arcs have no corner radii, so `radii` carries the precomputed
        // (sin, cos) of the mid angle (xy) and of the half sweep (zw).
        let dist = sdf_arc_band(
            rect_pos,
            frag.arc_params.xy,
            frag.stroke_params.w,
            frag.stroke_params.z,
            frag.radii.xy,
            frag.radii.zw,
            stroke_cap,
        );
        alpha = 1.0 - smoothstep(-0.5, 0.5, dist);
    } else if (DRAWS_STROKES & (shape_kind == SHAPE_KIND_STROKE)) {
        let dist = sdf_stroked_rounded_rect(
            local_pos,
            half_size,
            frag.radii,
            frag.stroke_params.x * 0.5,
            stroke_join,
        );
        alpha = 1.0 - smoothstep(-0.5, 0.5, dist);
    } else if (has_radii) {
        // Rounded rect: SDF + smoothstep for curved edges
        let dist = sdf_rounded_rect(local_pos, half_size, frag.radii);
        alpha = 1.0 - smoothstep(-0.5, 0.5, dist);
    } else {
        // Non-rounded rect: analytical box coverage.
        // Computes the exact fraction of each pixel covered by the rect,
        // producing constant visual weight (sum of alpha) regardless of
        // sub-pixel position. This prevents thin shapes (underlines, borders)
        // from changing apparent thickness during scroll.
        let cov_x = clamp(half_size.x + 0.5 - abs(local_pos.x), 0.0, 1.0);
        let cov_y = clamp(half_size.y + 0.5 - abs(local_pos.y), 0.0, 1.0);
        alpha = cov_x * cov_y;
    }

    if (alpha < 0.001) {
        discard;
    }

    return alpha;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    frag = input;
    return fragment();
}

@fragment
fn fs_solid(input: SolidOutput) -> @location(0) vec4<f32> {
    frag = full_output(input);
    return fragment();
}

@fragment
fn fs_clipped_fill(input: ClippedFillOutput) -> @location(0) vec4<f32> {
    frag = full_from_clipped_fill(input);
    return fragment();
}

// A pixel inside both the fill's corners and its clip's takes the colour
// whole, as the full ladder would give it, without either distance field.
@fragment
fn fs_rounded_fill(input: RoundedFillOutput) -> @location(0) vec4<f32> {
    let p = input.clip_position.xy + uniforms.viewport_offset;
    let interior = input.interior;
    let inside = (p.x >= interior.x) & (p.x <= interior.z) & (p.y >= interior.y) & (p.y <= interior.w);
    if (!SHAPE_DISCARD & inside) {
        return input.color;
    }
    frag = full_from_rounded_fill(input);
    return fragment();
}

// A pixel in a stroke's hole is discarded, as the full ladder discards it,
// before either distance field.
@fragment
fn fs_rounded_stroke(input: RoundedStrokeOutput) -> @location(0) vec4<f32> {
    let p = input.clip_position.xy + uniforms.viewport_offset;
    let q = abs(p - (input.rect.xy + input.rect.zw * 0.5));
    if (!SHAPE_FLAT & (all(q <= input.hole.xy) | all(q <= input.hole.zw))) {
        discard;
    }
    frag = full_from_rounded_stroke(input);
    return fragment();
}

@fragment
fn fs_plain_fill(input: PlainFillOutput) -> @location(0) vec4<f32> {
    frag = full_from_plain_fill(input);
    return fragment();
}

@fragment
fn fs_dithered_fill(input: DitheredFillOutput) -> @location(0) vec4<f32> {
    frag = full_from_dithered_fill(input);
    return fragment();
}

// The share of the pixel a flat slice covers after its clip, as
// `shape_record_coverage` takes a slice's.
fn slice_coverage(fragment_position: vec2<f32>, edges: vec4<f32>, bottom: vec4<f32>, clip_rect: vec4<f32>) -> f32 {
    if (SHAPE_DISCARD) {
        discard;
    }
    let p = fragment_position + uniforms.viewport_offset;
    let outside = (p.x < clip_rect.x) | (p.x > clip_rect.x + clip_rect.z)
        | (p.y < clip_rect.y) | (p.y > clip_rect.y + clip_rect.w);
    if (SHAPE_CLIPPED & (clip_rect.z > 0.0) & (clip_rect.w > 0.0) & outside) {
        discard;
    }
    if (SHAPE_FLAT) {
        return 1.0;
    }
    let open = select(0u, 1u, bottom.z < 0.0) | select(0u, 2u, bottom.w < 0.0);
    if ((open == 0u) & (p.y >= max(edges.z, edges.w) + 0.5) & (p.y <= min(bottom.x, bottom.y) - 0.5)) {
        return 1.0;
    }
    let coverage = trapezoid_coverage(p, edges, vec4<f32>(bottom.xy, abs(bottom.zw)), open, false);
    if (coverage < 0.001) {
        discard;
    }
    return coverage;
}

@fragment
fn fs_slice(input: SliceOutput) -> @location(0) vec4<f32> {
    let coverage = slice_coverage(input.clip_position.xy, input.edges, input.bottom, input.clip_rect);
    return vec4<f32>(input.color.rgb, input.color.a * coverage);
}

fn slice_ramp_color(first: vec4<f32>, last: vec4<f32>, ramp: vec3<f32>) -> vec4<f32> {
    let color = mix(first, last, clamp(ramp.z, 0.0, 1.0));
    if (ramp.x > UNDITHERED * 0.5 && color.a > 0.0) {
        let offset = gradient_dither(ramp.xy) * (1.0 / 255.0);
        return vec4<f32>(clamp(color.rgb + vec3<f32>(offset), vec3<f32>(0.0), vec3<f32>(1.0)), color.a);
    }
    return color;
}

@fragment
fn fs_gradient_slice(input: GradientSliceOutput) -> @location(0) vec4<f32> {
    let coverage = slice_coverage(input.clip_position.xy, input.edges, input.bottom, input.clip_rect);
    let color = slice_ramp_color(input.color, input.color_end, input.ramp);
    return vec4<f32>(color.rgb, color.a * coverage);
}

@fragment
fn fs_rounded_slice(input: RoundedSliceOutput) -> @location(0) vec4<f32> {
    let p = input.clip_position.xy + uniforms.viewport_offset;
    let interior = input.interior;
    let inside = (p.x >= interior.x) & (p.x <= interior.z) & (p.y >= interior.y) & (p.y <= interior.w);
    var coverage = 1.0;
    if (SHAPE_DISCARD | !inside) {
        // The clip first: the edges' test after it needs fewer registers.
        if (input.clip_radius > 0.0) {
            let half_size = input.clip_rect.zw * 0.5;
            coverage = clip_coverage(p - (input.clip_rect.xy + half_size), half_size, input.clip_radius);
        }
        coverage *= slice_coverage(input.clip_position.xy, input.edges, input.bottom, input.clip_rect);
        if (coverage < 0.001) {
            discard;
        }
    }
    var color = input.color;
    if (SHAPE_DITHER) {
        color = slice_ramp_color(input.color, input.color_end, input.ramp);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}

@fragment
fn fs_gradient_fill(input: GradientFillOutput) -> @location(0) vec4<f32> {
    frag = full_from_gradient_fill(input);
    return fragment();
}

fn fragment() -> vec4<f32> {
    let turned = turned_by(frag.stroke_params.y);
    let rect_pos = segment_position(frag.clip_position.xy, frag.world_pos.xy, turned);
    let alpha = shape_coverage_alpha(rect_pos, turned);
    if (SHAPE_FLAT) {
        return frag.color;
    }

    var color = frag.color;
    var is_gradient = false;

    // Apply gradient if needed; a solid batch fixes the brush to solid and the
    // whole ladder folds away. Each kind finds the ramp position, and one
    // site samples the ramp, which a driver expands once.
    let carried_brush = select(frag.brush.x & BRUSH_KIND_MASK, 0u, SHAPE_SOLID);
    let brush_type = select(carried_brush, u32(max(BRUSH_KIND_FIXED, 0)), BRUSH_KIND_FIXED >= 0);
    var raw_t = 0.0;
    if (brush_type == 1u) {
        // Linear gradient projected from start.xy to end.xy
        let start = frag.gradient_params.xy;
        let dir = frag.gradient_params.zw - start;
        raw_t = dot(rect_pos - start, dir) / max(dot(dir, dir), 0.00001);
    } else if (brush_type == 2u) {
        // Radial gradient: distance from the centre over the radius.
        raw_t = length(rect_pos - frag.gradient_params.xy) / max(frag.gradient_params.z, 0.00001);
    } else if (brush_type == 3u) {
        // Sweep gradient: the angle around the centre.
        let offset = rect_pos - frag.gradient_params.xy;
        // From 3 o'clock, clockwise, as Compose's sweep.
        raw_t = fract(atan2(offset.y, offset.x) / (2.0 * 3.14159265358979));
    }
    if ((brush_type >= 1u) & (brush_type <= 3u)) {
        let sample = remap_gradient_t(raw_t, frag.brush.w);
        if (!sample.valid) {
            color = vec4<f32>(0.0);
        } else {
            color = gradient_color(sample.t);
            is_gradient = true;
        }
    }

    // Dither the gradient, and only the gradient — a solid brush has no ramp
    // to band, and Skia leaves it alone too, which is why solid fills already
    // land byte-for-byte on the Compose build's.
    let vertex_gradient = SHAPE_DITHER & (frag.world_pos.z > UNDITHERED * 0.5);
    if ((is_gradient || vertex_gradient) && color.a > 0.0) {
        let offset = gradient_dither(frag.world_pos.zw) * (1.0 / 255.0);
        color = vec4<f32>(clamp(color.rgb + vec3<f32>(offset), vec3<f32>(0.0), vec3<f32>(1.0)),
                          color.a);
    }

    return vec4<f32>(color.rgb, color.a * alpha);
}
