
struct BlurUniforms {
    direction_and_radius: vec4<f32>,      // direction.xy, radius.xy in source texels
    texture_size_and_tile_mode: vec4<f32>,// sampled texture size.xy, tile_mode, unused
    source_region: vec4<f32>,             // x, y, width, height in source texels; zero = whole
    dest_region: vec4<f32>,               // x, y, width, height in destination pixels; zero = whole
    pairs: array<vec4<f32>, 16>,
    kernel: vec4<f32>,                    // pairs, total weight, the tail's share and lightening
    tail: vec4<f32>,                      // x, y, width, height of the tail's picture in source texels
}

@group(0) @binding(0) var input_texture: texture_2d<f32>;
@group(0) @binding(1) var input_sampler: sampler;
@group(1) @binding(0) var<uniform> blur: BlurUniforms;

// The source texels one destination pixel of the downsample stands for on
// each axis. A pipeline constant, so the block's fetch loops unroll.
override BLUR_BLOCK: i32 = 2;

override BLUR_TILE_MODE: u32 = 0u;

// Whether the vertical pass mixes the tail's picture into the blur.
override BLUR_HAS_TAIL: bool = false;

fn inside_unit_bounds(uv: vec2<f32>) -> f32 {
    let inside = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0;
    return select(0.0, 1.0, inside);
}

// The source region in texels: the whole texture unless the uniform names
// a packed region of it.
fn source_region() -> vec4<f32> {
    let region = blur.source_region;
    if (region.z > 0.5 && region.w > 0.5) {
        return region;
    }
    return vec4<f32>(0.0, 0.0, blur.texture_size_and_tile_mode.xy);
}

// A region-local coordinate in [0, 1] mapped onto the texture, held to the
// region's texel centers so a bilinear tap never reads beside the region:
// regions are packed edge to edge, and the edge reads as a dedicated
// texture's clamp-to-edge would.
fn region_texture_uv(local: vec2<f32>) -> vec2<f32> {
    let region = source_region();
    let texture_size = max(blur.texture_size_and_tile_mode.xy, vec2<f32>(1.0, 1.0));
    let half_texel = 0.5 / max(region.zw, vec2<f32>(1.0, 1.0));
    let held = clamp(local, half_texel, vec2<f32>(1.0, 1.0) - half_texel);
    return (region.xy + held * region.zw) / texture_size;
}

// The texture value at a region-local coordinate under the tile mode:
// mirrored or repeated into [0, 1], or held to the region's edge.
fn tiled_sample(uv: vec2<f32>) -> vec4<f32> {
    if (BLUR_TILE_MODE == 2u) {
        // Mirror: ... 0->1, 1->0, repeat.
        let wrap_x = uv.x - floor(uv.x / 2.0) * 2.0;
        let wrap_y = uv.y - floor(uv.y / 2.0) * 2.0;
        let mirrored_uv = vec2<f32>(
            select(wrap_x, 2.0 - wrap_x, wrap_x > 1.0),
            select(wrap_y, 2.0 - wrap_y, wrap_y > 1.0),
        );
        return textureSampleLevel(input_texture, input_sampler, region_texture_uv(mirrored_uv), 0.0);
    }
    if (BLUR_TILE_MODE == 1u) {
        // Repeated: wrap to [0,1).
        let repeated_uv = vec2<f32>(uv.x - floor(uv.x), uv.y - floor(uv.y));
        return textureSampleLevel(input_texture, input_sampler, region_texture_uv(repeated_uv), 0.0);
    }
    // Clamp and decal: hold to the region's edge; decal drops the taps
    // outside through their weights.
    let clamped_uv = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0));
    return textureSampleLevel(input_texture, input_sampler, region_texture_uv(clamped_uv), 0.0);
}

// A tap's weight under the tile mode: zero outside the region for decal.
fn tap_weight(uv: vec2<f32>, weight: f32) -> f32 {
    return select(weight, weight * inside_unit_bounds(uv), BLUR_TILE_MODE == 3u);
}

// The fragment's place in its destination region, in [0, 1]: the whole
// target unless the uniform names a region of it. One region-local unit
// spans one source region.
fn region_local(input: VertexOutput) -> vec2<f32> {
    let dest = blur.dest_region;
    if (dest.z > 0.5 && dest.w > 0.5) {
        return (input.position.xy - dest.xy) / dest.zw;
    }
    return input.uv;
}

// Where a fragment's taps land: its region-local coordinate and one source
// texel along each axis there, and, for the modes that hold taps to the
// region's edge, the same fragment in texture coordinates with the texel
// centres at the region's edges. Holding a tap commutes with the region's
// affine map onto the texture, so those modes offset and clamp a texture
// coordinate per tap instead of mapping each tap onto the texture.
struct KernelFrame {
    local: vec2<f32>,
    step: vec2<f32>,
    center: vec2<f32>,
    texel: vec2<f32>,
    low: vec2<f32>,
    high: vec2<f32>,
}

fn kernel_frame(input: VertexOutput) -> KernelFrame {
    let local = region_local(input);
    let region = source_region();
    let texture_size = max(blur.texture_size_and_tile_mode.xy, vec2<f32>(1.0, 1.0));
    let source_size = max(region.zw, vec2<f32>(1.0, 1.0));
    let half_texel = 0.5 / source_size;
    return KernelFrame(
        local,
        1.0 / source_size,
        (region.xy + local * region.zw) / texture_size,
        region.zw / (source_size * texture_size),
        (region.xy + half_texel * region.zw) / texture_size,
        (region.xy + (vec2<f32>(1.0, 1.0) - half_texel) * region.zw) / texture_size,
    );
}

// The texture `offset` source texels from the fragment, under the tile mode.
fn kernel_tap(frame: KernelFrame, offset: vec2<f32>) -> vec4<f32> {
    if ((BLUR_TILE_MODE == 0u) | (BLUR_TILE_MODE == 3u)) {
        let uv = clamp(frame.center + frame.texel * offset, frame.low, frame.high);
        return textureSampleLevel(input_texture, input_sampler, uv, 0.0);
    }
    return tiled_sample(frame.local + frame.step * offset);
}

// The downsample: each destination pixel is the average of the block of
// source texels it stands for. The pixel's centre is the block's centre, a
// texel corner for an even block, so the fetches at every other corner
// across the block read each of its texels once through the bilinear
// filter: one fetch for a block of two, four for a block of four.
@fragment
fn blur_downsample_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let frame = kernel_frame(input);
    if (BLUR_BLOCK < 4) {
        return kernel_tap(frame, vec2<f32>(0.0, 0.0));
    }
    let sum = kernel_tap(frame, vec2<f32>(-1.0, -1.0))
        + kernel_tap(frame, vec2<f32>(1.0, -1.0))
        + kernel_tap(frame, vec2<f32>(-1.0, 1.0))
        + kernel_tap(frame, vec2<f32>(1.0, 1.0));
    return sum / 4.0;
}

@fragment
fn blur_mean_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let source = source_region();
    let horizontal = blur.direction_and_radius.x > 0.5;
    let local = region_local(input);
    let count = i32(select(source.w, source.z, horizontal));
    let row = min(i32(local.y * source.w), i32(source.w) - 1);
    var sum = vec4<f32>(0.0);
    for (var index = 0; index < count; index += 1) {
        let offset = select(vec2<i32>(0, index), vec2<i32>(index, row), horizontal);
        sum += textureLoad(input_texture, vec2<i32>(source.xy) + offset, 0);
    }
    return sum / f32(max(count, 1));
}

// One side of one pair of kernel taps along the pass's axis: the bilinear
// fetch standing for both taps, or under decal the fetch for the taps the
// region keeps, weighted by what they keep. A tap the decal mode drops
// leaves the fetch on its partner alone and keeps its weight in the total,
// as the transparent texel it reads would: the kernel fades out past the
// region instead of renormalising to what is left.
fn kernel_side(frame: KernelFrame, axis: vec2<f32>, pair: vec4<f32>, inner: f32) -> vec4<f32> {
    if (BLUR_TILE_MODE != 3u) {
        return kernel_tap(frame, axis * pair.z) * pair.w;
    }
    let outer = inner + 1.0;
    let e1 = tap_weight(frame.local + frame.step * axis * inner, pair.x);
    let e2 = tap_weight(frame.local + frame.step * axis * outer, pair.y);
    let e = e1 + e2;
    if (e <= 0.0) {
        return vec4<f32>(0.0);
    }
    return kernel_tap(frame, axis * ((inner * e1 + outer * e2) / e)) * e;
}

// Both sides of pair `inner` (the pair's inner tap, in taps from the
// fragment).
fn kernel_pair(frame: KernelFrame, axis: vec2<f32>, pair: vec4<f32>, inner: f32) -> vec4<f32> {
    return kernel_side(frame, -axis, pair, inner) + kernel_side(frame, axis, pair, inner);
}

// One axis of the separable kernel over a source whose texels are the
// destination's pixels, or coarser: a step is one source texel, so a pass
// reading the downscaled scratch back up to full size steps by the scratch
// texel, and the radius counts those texels. The taps at i and i + 1 on one
// side become one bilinear fetch between them, placed where the filter
// hands each its Gaussian weight, so the kernel keeps every weight and
// costs half the fetches. One guarded call per pair of the uniform table,
// whose length is `BLUR_TAP_PAIRS` on the CPU side: indexed by a constant,
// the table stays in uniform registers, where a loop over it would load
// each pair from memory, and the guards shrink the work with the radius.
@fragment
fn blur_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let frame = kernel_frame(input);
    let axis = blur.direction_and_radius.xy;
    let pair_count = i32(blur.kernel.x);
    var color = kernel_tap(frame, vec2<f32>(0.0, 0.0)) * tap_weight(frame.local, 1.0);
    if (pair_count > 0) { color = color + kernel_pair(frame, axis, blur.pairs[0], 1.0); }
    if (pair_count > 1) { color = color + kernel_pair(frame, axis, blur.pairs[1], 3.0); }
    if (pair_count > 2) { color = color + kernel_pair(frame, axis, blur.pairs[2], 5.0); }
    if (pair_count > 3) { color = color + kernel_pair(frame, axis, blur.pairs[3], 7.0); }
    if (pair_count > 4) { color = color + kernel_pair(frame, axis, blur.pairs[4], 9.0); }
    if (pair_count > 5) { color = color + kernel_pair(frame, axis, blur.pairs[5], 11.0); }
    if (pair_count > 6) { color = color + kernel_pair(frame, axis, blur.pairs[6], 13.0); }
    if (pair_count > 7) { color = color + kernel_pair(frame, axis, blur.pairs[7], 15.0); }
    if (pair_count > 8) { color = color + kernel_pair(frame, axis, blur.pairs[8], 17.0); }
    if (pair_count > 9) { color = color + kernel_pair(frame, axis, blur.pairs[9], 19.0); }
    if (pair_count > 10) { color = color + kernel_pair(frame, axis, blur.pairs[10], 21.0); }
    if (pair_count > 11) { color = color + kernel_pair(frame, axis, blur.pairs[11], 23.0); }
    if (pair_count > 12) { color = color + kernel_pair(frame, axis, blur.pairs[12], 25.0); }
    if (pair_count > 13) { color = color + kernel_pair(frame, axis, blur.pairs[13], 27.0); }
    if (pair_count > 14) { color = color + kernel_pair(frame, axis, blur.pairs[14], 29.0); }
    if (pair_count > 15) { color = color + kernel_pair(frame, axis, blur.pairs[15], 31.0); }
    color = color / max(blur.kernel.y, 0.00001);
    if (BLUR_HAS_TAIL) {
        return with_tail(color, frame.local);
    }
    return color;
}

// The tail of a blur: a second blur, far wider, whose picture has a pixel for a
// block of texels that is even on both axes. The horizontal pass draws the
// picture: the kernel along x from between two texels, and along y the average
// of the block, two rows a fetch. A row past the region has no share in it.
@fragment
fn blur_tail_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let frame = kernel_frame(input);
    let rows = blur.source_region.w / blur.dest_region.w;
    let below = (1.0 - frame.local.y) * blur.source_region.w;
    let pair_count = i32(blur.kernel.x);
    var color = vec4<f32>(0.0);
    var total = 0.0;
    for (var y = 1.0 - 0.5 * rows; y < 0.5 * rows; y += 2.0) {
        let inside = clamp(0.5 * (below - y + 1.0), 0.0, 1.0);
        var row = kernel_tap(frame, vec2<f32>(0.0, y));
        for (var pair = 0; pair < pair_count; pair += 1) {
            let tap = blur.pairs[pair];
            row += (kernel_tap(frame, vec2<f32>(-tap.z, y)) + kernel_tap(frame, vec2<f32>(tap.z, y))) * tap.w;
        }
        color += row * inside;
        total += inside;
    }
    return color / (max(total, 0.00001) * max(blur.kernel.y, 0.00001));
}

// The weights of two rows of the tail's picture, `distance` rows from the
// fragment: a bell that ends three rows away, times the part of each row that
// lies inside the picture.
fn tail_weights(rows: vec2<f32>, distance: vec2<f32>) -> vec2<f32> {
    let bell = max(1.0 - distance * distance / 9.0, vec2<f32>(0.0));
    return bell * bell * clamp(min(rows + 1.0, blur.tail.w - rows), vec2<f32>(0.0), vec2<f32>(1.0));
}

// `color` with the tail at the place `local` of the region mixed in: six rows of
// its picture, two a fetch.
fn with_tail(color: vec4<f32>, local: vec2<f32>) -> vec4<f32> {
    let texture_size = max(blur.texture_size_and_tile_mode.xy, vec2<f32>(1.0, 1.0));
    let place = local * blur.tail.zw;
    let x = clamp(place.x, 0.5, ceil(blur.tail.z) - 0.5);
    let first = floor(place.y + 0.5) - 3.0;
    var tail = vec4<f32>(0.0);
    var total = 0.0;
    for (var pair = 0; pair < 3; pair += 1) {
        let rows = first + 2.0 * f32(pair) + vec2<f32>(0.0, 1.0);
        let weights = tail_weights(rows, rows + 0.5 - place.y);
        let weight = weights.x + weights.y;
        let y = rows.x + 0.5 + weights.y / max(weight, 0.00001);
        let uv = (blur.tail.xy + vec2<f32>(x, y)) / texture_size;
        tail += textureSampleLevel(input_texture, input_sampler, uv, 0.0) * weight;
        total += weight;
    }
    tail = tail / max(total, 0.00001);
    let mixed = mix(color, tail, blur.kernel.z);
    return mix(mixed, max(mixed, tail), blur.kernel.w);
}
