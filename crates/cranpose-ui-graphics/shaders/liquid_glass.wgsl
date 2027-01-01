// Uniform accessors
fn get_float(index: u32) -> f32 {
    return u[index / 4u][index % 4u];
}

fn get_vec2(index: u32) -> vec2<f32> {
    return vec2<f32>(get_float(index), get_float(index + 1u));
}

// Renderer-reserved slots 236..240: the region of the input texture this
// effect reads (x, y, width, height in texels), zero when the input is the
// whole texture. Every sample goes through `map_uv`, which holds the
// coordinate to the region's texel centers, so a region packed edge to edge
// beside other effects' inputs reads only its own texels and its edge reads
// exactly as a dedicated texture's clamp-to-edge would.
fn region_extent() -> vec4<f32> {
    let region = get_vec4(236u);
    let dims = vec2<f32>(textureDimensions(input_texture));
    if region.z > 0.5 && region.w > 0.5 {
        return region;
    }
    return vec4<f32>(0.0, 0.0, dims.x, dims.y);
}

// Renderer-reserved slots 252/253: the LOGICAL pixel extent the input
// region represents, larger than the region when it is rasterized smaller
// (a blur chain's scratch-size intermediate). Pixel-calibrated offsets
// divide by the logical extent: dividing by the physical dimensions of a
// quarter-scale texture would inflate every displacement fourfold.
fn logical_extent() -> vec2<f32> {
    return get_vec2(252u);
}

// The region as a map from region-local uv to texture uv, computed once
// per fragment and threaded through the sampling helpers so no tap pays for
// a texture query or a uniform fetch.
struct RegionMap {
    offset: vec2<f32>,
    scale: vec2<f32>,
    half_texel: vec2<f32>,
}

fn map_of(region: vec4<f32>) -> RegionMap {
    let dims = max(vec2<f32>(textureDimensions(input_texture)), vec2<f32>(1.0));
    return RegionMap(region.xy / dims, region.zw / dims, 0.5 / max(region.zw, vec2<f32>(1.0)));
}

fn map_uv(map: RegionMap, local_uv: vec2<f32>) -> vec2<f32> {
    let held = clamp(local_uv, map.half_texel, vec2<f32>(1.0) - map.half_texel);
    return map.offset + held * map.scale;
}

fn get_vec4(index: u32) -> vec4<f32> {
    return vec4<f32>(get_float(index), get_float(index + 1u), get_float(index + 2u), get_float(index + 3u));
}

// Renderer-reserved slots 232..236: the first substrate region, the source
// blurred by the adaptive frost's neighbourhood radius and packed in the
// same texture at the blur's scratch size; zero when the renderer packed
// none. Read through its own map, held to its texel centers.
fn substrate_map() -> RegionMap {
    return map_of(get_vec4(232u));
}

fn has_substrate() -> bool {
    let region = get_vec4(232u);
    return region.z > 0.5 && region.w > 0.5;
}

// Material specialization. Every optional feature of this program is gated
// by a uniform, and on a tiler the gates that are OFF still cost: their
// dead branches hold registers and their uniforms are fetched per fragment.
// Each flag below is a pipeline-overridable constant the renderer sets to
// `true` when the uniform it covers holds the feature's inactive value
// (`LIQUID_GLASS_SPECIALIZATIONS` on the Rust side is the one table of
// flags, slots and inactive values). A raised flag replaces the uniform read
// with that value — the same number the uniform carried, so every
// downstream expression is unchanged and the specialized pipeline is
// byte-identical to the general one; the compiler then removes the dead
// feature. Measured on Mali-G76: the showcase card material fell from
// 47 ms to 21 ms of isolated effect-pass time per frame.
override GLASS_LOUPE_OFF: bool = false;
override GLASS_FOLD_OFF: bool = false;
override GLASS_SCENE_SHAPES_OFF: bool = false;
override GLASS_WOBBLE_OFF: bool = false;
override GLASS_ELLIPSE_BLEND_OFF: bool = false;
override GLASS_STRAIN_OFF: bool = false;
override GLASS_DIRECTIONAL_REFRACTION_OFF: bool = false;
override GLASS_TOUCH_OFF: bool = false;
override GLASS_CONTENT_MASK_OFF: bool = false;
override GLASS_OPTICAL_BLUR_OFF: bool = false;
override GLASS_SHADOW_OFF: bool = false;
override GLASS_RING_SHADOW_OFF: bool = false;
override GLASS_CONTOUR_HIGHLIGHT_OFF: bool = false;
override GLASS_ZOOM_OFF: bool = false;
override GLASS_PHYSICAL_REFRACTION_OFF: bool = false;
override GLASS_DISPERSION_OFF: bool = false;
override GLASS_ADAPTIVE_FROST_OFF: bool = false;
override GLASS_INK_OFF: bool = false;
override GLASS_RIM_STYLE_OFF: bool = false;
override GLASS_KEY_FILL_OFF: bool = false;
override GLASS_SEPARATE_CONTENT_OFF: bool = false;
override GLASS_TONE_CURVE_OFF: bool = false;
override GLASS_PANE_OFF: bool = false;
// The pane's wide blur follows the refraction. Uniform 167 holds it in place.
override GLASS_PANE_STILL_OFF: bool = false;
override GLASS_INSET_SHADOW_OFF: bool = false;
override GLASS_HOLDING_OFF: bool = false;
// A fully active material (uniform 111 at one or above) clamps to exactly
// one, so the raised flag drops the resting, drained and partial-coverage
// paths. They are dead there, but a runtime activity keeps their registers:
// on Mali-G76 the card interior needs 53 with them and 32 without.
override GLASS_PARTIAL_ACTIVITY_OFF: bool = false;
override GLASS_CAPSULE_SMOOTHING_OFF: bool = false;
override GLASS_TINT_TRANSMISSION_OFF: bool = false;
// A popover's tail (uniform 84 is its reach); every other material leaves it out.
override GLASS_TAIL_OFF: bool = false;
override GLASS_SEPARATE_CORNERS_OFF: bool = false;
// The waves on the outline (uniform 12 is their height).
override GLASS_RIPPLE_OFF: bool = false;
// The lens of a drop (uniform 34 is the width of its edge).
override GLASS_LENS_OFF: bool = false;
// The interior guard: every rim term (meniscus, bevel, border line,
// specular, the opposite-wall reflection) is a product with a band weight
// that is exactly zero deeper inside the shape than `rim_reach`, so a
// fragment there skips the gradient's two extra SDF evaluations and the
// reflection's five taps and lands on the same bits. Off, the reference
// evaluates everything everywhere; the renderer raises it with the other
// specializations, and the parity test holds the two byte-identical.
override GLASS_INTERIOR_GUARD: bool = false;
// The optical stage the material draws (uniform 147), pinned by the
// renderer so each stage compiles only its own path; -1 reads the uniform.
override GLASS_OPTICAL_STAGE: i32 = -1;
override GLASS_REFRACTION_MODE: i32 = -1;
override GLASS_CONTENT_MASK_MODE: i32 = -1;
override GLASS_KEY_FILL_MODE: i32 = -1;
override GLASS_FACE_TONE_MODE: i32 = -1;
// Whether the glass is a drop of water, which takes a path of its own.
override GLASS_LENS_MODE: i32 = -1;

fn glass_refraction_mode() -> f32 {
    return select(select(get_float(130u), 0.0, GLASS_DIRECTIONAL_REFRACTION_OFF), f32(GLASS_REFRACTION_MODE), GLASS_REFRACTION_MODE >= 0);
}

// SDF for rounded rectangle
fn sd_round_rect(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(radius);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

// The distance to a rounded rect whose round ends reach `long` along x, as the ends of a drop do.
// A corner of a long drop is a superellipse, which has a blunt end and runs into its sides without
// a bend.
fn sd_drop(p: vec2<f32>, half_size: vec2<f32>, radius: f32, long: f32) -> f32 {
    let q = abs(p) - half_size + vec2<f32>(long, radius);
    let sides = max(q.x - long, q.y - radius);
    let away = max(q, vec2<f32>(0.0)) * vec2<f32>(radius / max(long, 0.001), 1.0);
    if max(away.x, away.y) <= 0.0 {
        return sides;
    }
    let long_drop = max(half_size.x, half_size.y) / max(min(half_size.x, half_size.y), 1.0) - 1.0;
    let sharp = 1.0 - radius / min(half_size.x, half_size.y);
    let power = 2.0 + 0.5 * max(smoothstep(0.2, 0.8, long_drop), smoothstep(0.0, 0.3, sharp));
    // The longer of the two ways stands for one, so each power is taken once.
    let most = max(away.x, away.y);
    let share = min(away.x, away.y) / most;
    let less = pow(share, power);
    let root = pow(1.0 + less, 1.0 / power);
    let steep = vec2<f32>(1.0, less / max(share, 0.0001)) * (root / (1.0 + less));
    let slope = length(select(steep.yx, steep, away.x >= away.y) * vec2<f32>(radius / max(long, 0.001), 1.0));
    return max(sides, (most * root - radius) / max(slope, 0.0001));
}

fn sd_ellipse_approx(p: vec2<f32>, half_size: vec2<f32>) -> f32 {
    let safe_half = max(half_size, vec2<f32>(0.001));
    return (length(p / safe_half) - 1.0) * min(safe_half.x, safe_half.y);
}

struct OpticalSample {
    interior: f32,
    edge_light: f32,
    face_light: f32,
}

const WCKSRD_GRADIENT_EXTENT_DP: f32 = 1.3333334;
const WCKSRD_EDGE_EXTENT_DP: f32 = 0.33333334;

// ONE anti-aliasing policy for every optical band: a transition narrower
// than a physical pixel quantizes into staircase arcs, so every band
// width in px passes through this floor. The original wcKSRD ran at one
// fixed screen scale where its constants were safe; this port derives
// band widths from material and density, and each can go sub-pixel
// independently.
const MIN_BAND_WIDTH_PX: f32 = 1.0;
const MIN_LINE_WIDTH_PX: f32 = 1.4;

fn floored_band_width(width_px: f32) -> f32 {
    return max(width_px, MIN_BAND_WIDTH_PX);
}

fn wcksrd_meniscus(
    distance: f32,
    lens_refraction: f32,
    gradient_extent: f32,
) -> f32 {
    // Each edge ramp spans lens_refraction/4 px; keep it >= a pixel.
    let ramp = floored_band_width(lens_refraction * 0.25);
    let gradient_outer = clamp(-(distance - gradient_extent) / ramp, 0.0, 1.0);
    let gradient_inner = clamp(-(distance + gradient_extent) / ramp, 0.0, 1.0);
    return gradient_outer - gradient_inner;
}

// A surface reflection is bounded by the physical coating/rim thickness, not
// by the distance travelled by the refracted backdrop ray. Keeping this band
// separate lets a deep optic bend content without painting that full depth as
// a bright bevel on regular surface glass.
fn wcksrd_surface_rim(distance: f32, gradient_extent: f32) -> f32 {
    let rim_extent = floored_band_width(gradient_extent);
    return 1.0 - smoothstep(0.0, rim_extent, max(-distance, 0.0));
}

fn opposite_side_reflection_displacement(
    local_position: vec2<f32>,
    outward_normal: vec2<f32>,
    half_size: vec2<f32>,
    corner_radius: f32,
) -> vec2<f32> {
    let radius = clamp(
        corner_radius,
        0.0,
        min(half_size.x, half_size.y),
    );
    let core_half_size = max(half_size - vec2<f32>(radius), vec2<f32>(0.0));
    let opposite_support = dot(abs(outward_normal), core_half_size) + radius;
    let opposite_surface = -outward_normal * opposite_support;
    return opposite_surface - local_position;
}

// The rim FOLD: within the band the sampling distance reaches out fast
// (band start -> crest just inside the rim), then walks back down a long
// descending branch — replaying the lens interior mirrored toward the edge.
// Measured on the reference toggle (band 6dp of inradius, crest 0.94,
// slope -1 keeps mirrored content near its original scale).
fn fold_source_units(
    xr: f32,
    band_start: f32,
    crest_xr: f32,
    fold_peak: f32,
    mirror_slope: f32,
) -> f32 {
    if xr <= crest_xr {
        return mix(band_start, fold_peak, smoothstep(band_start, crest_xr, xr));
    }
    return fold_peak + mirror_slope * (xr - crest_xr);
}

// Polynomial smooth minimum — SDF metaball gluing: shapes within `k` of
// each other neck together like merging droplets.
fn smin(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return min(a, b);
    }
    let h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}

fn catmull_rom_weight(distance: f32) -> f32 {
    let x = abs(distance);
    if x <= 1.0 {
        return ((1.5 * x - 2.5) * x) * x + 1.0;
    }
    if x < 2.0 {
        return ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0;
    }
    return 0.0;
}

// A refractive lookup is a resample, not a blur. A single bilinear tap loses
// the high-frequency glyph and icon detail as soon as the coordinate field
// magnifies it. Catmull-Rom reconstructs the sharp source path from the same
// backdrop texture; intentionally blurred glass continues through the 9x9
// wcKSRD footprint below.
fn sample_wcksrd_sharp_path(map: RegionMap, uv: vec2<f32>, tex_size: vec2<f32>) -> vec4<f32> {
    let sample_position = uv * tex_size - vec2<f32>(0.5);
    let base = floor(sample_position);
    let fraction = sample_position - base;
    var reconstructed = vec4<f32>(0.0);
    for (var y = -1; y <= 2; y = y + 1) {
        let weight_y = catmull_rom_weight(f32(y) - fraction.y);
        for (var x = -1; x <= 2; x = x + 1) {
            let weight_x = catmull_rom_weight(f32(x) - fraction.x);
            let sample_uv = clamp(
                (base + vec2<f32>(f32(x), f32(y)) + vec2<f32>(0.5)) / tex_size,
                vec2<f32>(0.0),
                vec2<f32>(1.0),
            );
            reconstructed = reconstructed
                + textureSampleLevel(input_texture, input_sampler, map_uv(map, sample_uv), 0.0)
                    * weight_x
                    * weight_y;
        }
    }
    return clamp(reconstructed, vec4<f32>(0.0), vec4<f32>(1.0));
}

fn sample_wcksrd_path(
    map: RegionMap,
    uv: vec2<f32>,
    tex_size: vec2<f32>,
    base_displacement: vec2<f32>,
    blur_radius: f32,
    reconstruct_sharp: bool,
) -> vec4<f32> {
    let center_uv = clamp(
        uv + base_displacement / tex_size,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    if blur_radius <= 0.0 {
        if reconstruct_sharp {
            return sample_wcksrd_sharp_path(map, center_uv, tex_size);
        }
        return textureSampleLevel(input_texture, input_sampler, map_uv(map, center_uv), 0.0);
    }
    if reconstruct_sharp {
        // Loupe rims soften per pixel up to ~4.5px, wide enough that a
        // coarser grid ripples against the compressed re-image; only this
        // path keeps the dense 9x9 footprint.
        let blur_step = blur_radius / 4.0;
        var accumulated = vec4<f32>(0.0);
        for (var x = -4; x <= 4; x = x + 1) {
            for (var y = -4; y <= 4; y = y + 1) {
                let offset = vec2<f32>(f32(x), f32(y)) * blur_step / tex_size;
                accumulated = accumulated + textureSampleLevel(
                    input_texture,
                    input_sampler,
                    map_uv(map, clamp(center_uv + offset, vec2<f32>(0.0), vec2<f32>(1.0))),
                    0.0,
                );
            }
        }
        return accumulated / 81.0;
    }
    // Material glass caps this blur at 2px (heavier radii ride the separable
    // Gaussian pre-pass), so half-radius spacing keeps every tap within
    // bilinear reach of its neighbour: the same +/-radius footprint as the
    // 9x9 grid at under a third of the taps.
    let blur_step = blur_radius / 2.0;
    var accumulated = vec4<f32>(0.0);
    for (var x = -2; x <= 2; x = x + 1) {
        for (var y = -2; y <= 2; y = y + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * blur_step / tex_size;
            accumulated = accumulated + textureSampleLevel(
                input_texture,
                input_sampler,
                map_uv(map, clamp(center_uv + offset, vec2<f32>(0.0), vec2<f32>(1.0))),
                0.0,
            );
        }
    }
    return accumulated / 25.0;
}

// The low-frequency neighbourhood: one tap of the substrate the renderer
// blurred by the neighbourhood radius, or, without one, nine taps of the
// source a radius apart.
fn sample_adaptive_neighborhood(
    map: RegionMap,
    uv: vec2<f32>,
    tex_size: vec2<f32>,
    displacement: vec2<f32>,
    radius: f32,
) -> vec4<f32> {
    let center_uv = clamp(
        uv + displacement / tex_size,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    if (has_substrate()) {
        return textureSampleLevel(input_texture, input_sampler, map_uv(substrate_map(), center_uv), 0.0);
    }
    var accumulated = vec4<f32>(0.0);
    for (var x = -1; x <= 1; x = x + 1) {
        for (var y = -1; y <= 1; y = y + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * radius / tex_size;
            accumulated = accumulated + textureSampleLevel(
                input_texture,
                input_sampler,
                map_uv(map, clamp(center_uv + offset, vec2<f32>(0.0), vec2<f32>(1.0))),
                0.0,
            );
        }
    }
    return accumulated / 9.0;
}

fn sample_tangent_path(
    map: RegionMap,
    uv: vec2<f32>,
    tex_size: vec2<f32>,
    displacement: vec2<f32>,
    tangent: vec2<f32>,
    blur_radius: f32,
) -> vec4<f32> {
    let center_uv = clamp(
        uv + displacement / tex_size,
        vec2<f32>(0.0),
        vec2<f32>(1.0),
    );
    let tangent_length = length(tangent);
    let tangent_direction = select(
        vec2<f32>(1.0, 0.0),
        tangent / max(tangent_length, 0.001),
        tangent_length > 0.001,
    );
    let outer_offset = tangent_direction * blur_radius / tex_size;
    let inner_offset = outer_offset * 0.5;
    let center = textureSampleLevel(input_texture, input_sampler, map_uv(map, center_uv), 0.0);
    let inner = textureSampleLevel(
        input_texture,
        input_sampler,
        map_uv(map, clamp(center_uv - inner_offset, vec2<f32>(0.0), vec2<f32>(1.0))),
        0.0,
    ) + textureSampleLevel(
        input_texture,
        input_sampler,
        map_uv(map, clamp(center_uv + inner_offset, vec2<f32>(0.0), vec2<f32>(1.0))),
        0.0,
    );
    let outer = textureSampleLevel(
        input_texture,
        input_sampler,
        map_uv(map, clamp(center_uv - outer_offset, vec2<f32>(0.0), vec2<f32>(1.0))),
        0.0,
    ) + textureSampleLevel(
        input_texture,
        input_sampler,
        map_uv(map, clamp(center_uv + outer_offset, vec2<f32>(0.0), vec2<f32>(1.0))),
        0.0,
    );
    return center * 0.40 + inner * 0.20 + outer * 0.10;
}

struct EdgeLensRay {
    scene: GlassScene,
    sampling_position: vec2<f32>,
    half_size: vec2<f32>,
    distance: f32,
    lens_refraction: f32,
    transmission_refraction: f32,
    optical_zoom: f32,
    zoom_anchor: vec2<f32>,
    edge_normal: vec2<f32>,
    edge_reach: f32,
}


fn scene_normal(scene: GlassScene, position: vec2<f32>) -> vec2<f32> {
    let dx = scene_sdf(scene, position + vec2<f32>(0.5, 0.0))
        - scene_sdf(scene, position - vec2<f32>(0.5, 0.0));
    let dy = scene_sdf(scene, position + vec2<f32>(0.0, 0.5))
        - scene_sdf(scene, position - vec2<f32>(0.0, 0.5));
    let gradient = vec2<f32>(dx, dy);
    return gradient / max(length(gradient), 0.001);
}

fn edge_outer_displacement(field: EdgeLensRay, position: vec2<f32>) -> vec2<f32> {
    let distance = scene_sdf(field.scene, position);
    let normal = scene_normal(field.scene, position);
    let oval = position / max(field.half_size, vec2<f32>(0.001));
    let oval_direction = oval / max(length(oval), 0.001);
    let gradient = mix(normal, oval_direction, 0.5);
    let direction = gradient / max(length(gradient), 0.001);
    return direction * field.edge_reach * circular_displacement_profile(-distance, field.lens_refraction);
}

fn edge_face_displacement(field: EdgeLensRay, position: vec2<f32>) -> vec2<f32> {
    if field.optical_zoom == 1.0 {
        return vec2<f32>(0.0);
    }
    let distance = scene_sdf(field.scene, position);
    let depth = clamp(-distance / max(field.lens_refraction, 0.001), 0.0, 1.0);
    return (position - field.zoom_anchor) * (1.0 / field.optical_zoom - 1.0) * smoothstep(0.0, 1.0, depth);
}

struct EdgeSpectrum {
    direction: vec2<f32>,
    step: f32,
    vertical_scale: f32,
    opacity_near: f32,
    opacity_far: f32,
    fade_depth: f32,
    extent: f32,
}

fn edge_spectrum(depth: f32, step: f32, scale: f32) -> EdgeSpectrum {
    if get_float(155u) > 0.5 {
        let angle = get_float(148u);
        return EdgeSpectrum(vec2<f32>(sin(angle), cos(angle)), get_float(149u) * scale,
            get_float(150u), get_float(151u), get_float(152u), get_float(153u) * scale, get_float(154u) * scale);
    }
    return EdgeSpectrum(vec2<f32>(-0.2679492, 1.0), step, 0.8088, 1.0, 0.0, depth * (14.0 / 36.0), depth);
}

fn spectral_presence(spectrum: EdgeSpectrum, distance: f32) -> f32 {
    if spectrum.extent <= 0.0 || -distance >= spectrum.extent {
        return 0.0;
    }
    return mix(spectrum.opacity_near, spectrum.opacity_far, clamp(-distance / max(spectrum.fade_depth, 0.001), 0.0, 1.0));
}

fn sample_chromatic_edge_lens(
    map: RegionMap,
    uv: vec2<f32>,
    tex_size: vec2<f32>,
    field: EdgeLensRay,
    spectrum: EdgeSpectrum,
) -> vec3<f32> {
    let normal = field.edge_normal;
    let direction = spectrum.direction;
    let axis = vec2<f32>(normal.y * direction.y + normal.x * direction.x,
        (normal.x * direction.y - normal.y * direction.x) * spectrum.vertical_scale);
    var result = vec3<f32>(0.0);
    for (var sample = -3; sample <= 3; sample = sample + 1) {
        let shift = axis * (f32(sample) * spectrum.step);
        let ray = shift + edge_face_displacement(field, field.sampling_position + shift);
        let sample_uv = clamp(uv + ray / tex_size, vec2<f32>(0.0), vec2<f32>(1.0));
        let weights = vec3<f32>(max(f32(sample), 0.0) / 6.0,
            max(3.0 - abs(f32(sample)), 0.0) / 9.0,
            max(-f32(sample), 0.0) / 6.0);
        result += textureSampleLevel(input_texture, input_sampler, map_uv(map, sample_uv), 0.0).rgb * weights;
    }
    return result;
}

fn wcksrd_optics(
    local_position: vec2<f32>,
    half_size: vec2<f32>,
    distance: f32,
    requested_lens_refraction: f32,
    gradient_extent: f32,
    edge_extent: f32,
    edge_sharpness: f32,
    rim_style: f32,
    in_rim: bool,
) -> OpticalSample {
    let lens_refraction = max(requested_lens_refraction, 0.001);
    let interior = clamp(-distance / lens_refraction, 0.0, 1.0);
    var border = 0.0;
    var lighting_band = 0.0;
    if in_rim {
        let border_extent = max(edge_extent, MIN_LINE_WIDTH_PX);
        let border_gain = edge_extent / border_extent;
        let border_ramp = max(lens_refraction / max(edge_sharpness, 1.0), MIN_LINE_WIDTH_PX);
        border = (clamp(-(distance - edge_extent) / border_ramp, 0.0, 1.0)
            - clamp(-(distance + border_extent - edge_extent) / border_ramp, 0.0, 1.0))
            * border_gain;
        let optical_gradient_band = wcksrd_meniscus(
            distance,
            lens_refraction,
            gradient_extent,
        );
        lighting_band = mix(
            wcksrd_surface_rim(distance, gradient_extent),
            optical_gradient_band,
            clamp(rim_style, 0.0, 1.0),
        );
    }
    let source_y = -local_position.y / max(half_size.y, 1.0) * 0.29;
    let face_light = 0.5 * clamp(clamp(source_y, 0.0, 0.2) + 0.1, 0.0, 1.0)
        + 0.5 * clamp(clamp(-source_y, -1.0, 0.2) * lighting_band + 0.1, 0.0, 1.0);
    return OpticalSample(interior, border, face_light);
}

fn channel_lens_displacement(
    sampling_position: vec2<f32>,
    half_size: vec2<f32>,
    distance: f32,
    lens_refraction: f32,
    index_scale: f32,
    refraction_curve: f32,
    transmission_refraction: f32,
    optical_zoom: f32,
    zoom_anchor: vec2<f32>,
    loupe_mode: f32,
    loupe_activity: f32,
    loupe_magnification: f32,
    fold_displacement: vec2<f32>,
) -> vec2<f32> {
    let mode = glass_refraction_mode();
    let optical_position = sampling_position - zoom_anchor;
    let refraction_span = max(lens_refraction * index_scale, 0.001);
    let interior = clamp(-distance / refraction_span, 0.0, 1.0);
    var lens_scale = 0.0;
    var displacement = vec2<f32>(0.0);
    if mode > 0.5 && mode < 1.5 && loupe_mode <= 0.5 {
        if -distance < refraction_span {
            let normal = sampling_position / max(length(sampling_position), 0.001);
            let reach = max(get_float(131u), 0.0) * max(get_float(99u), 1.0);
            displacement = -normal * reach
                * circular_displacement_profile(-distance, lens_refraction * index_scale)
                * transmission_refraction;
        }
    } else {
        lens_scale = sin(pow(interior, refraction_curve) * 1.57);
        displacement = optical_position * (lens_scale - 1.0) * transmission_refraction;
    }
    if optical_zoom > 1.0 && loupe_mode <= 0.5 {
        // The projection gate follows the 4th power of the interior — the
        // dome is thickest at its apex and sheds the zoom well before the
        // rim band. A linear gate held mid-band samples pinned inside the
        // ridden content, so the descending branch never revisited the
        // well around it and the rim re-image lost its white ring + dark
        // line sequence (the reference "U"). With the steep gate the band
        // walks OUT to the unzoomed rim content, then the branch carries
        // it back to the boundary limit — one continuous sweep.
        let projection_gate = interior * interior * interior * interior;
        displacement += optical_position
            * (1.0 / optical_zoom - 1.0)
            * projection_gate;
    }
    if loupe_mode > 0.5 {
        let rim_bend = sampling_position
            * ((lens_scale - 1.0) / loupe_magnification);
        displacement = mix(displacement, rim_bend, loupe_activity);
    }
    return displacement + fold_displacement;
}

// Cheap screen-space hash for the anti-banding dither.
fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, vec3<f32>(p3.y, p3.z, p3.x) + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn apply_tone_and_lift(
    source: vec3<f32>,
    saturation: f32,
    contrast: f32,
    lift: f32,
) -> vec3<f32> {
    let source_luma = dot(source, vec3<f32>(0.2126, 0.7152, 0.0722));
    var toned = mix(vec3<f32>(source_luma), source, max(saturation, 0.0));
    let tone_luma = dot(toned, vec3<f32>(0.2126, 0.7152, 0.0722));
    toned = toned + vec3<f32>((tone_luma - 0.5) * (contrast - 1.0));
    if lift >= 0.0 {
        return vec3<f32>(1.0) - (vec3<f32>(1.0) - toned) * (1.0 - lift);
    }
    return toned * (1.0 + lift);
}

// Extra scene shapes for the liquid field: every glass shape near another
// GLUES to it via a smooth union — the growing menu bubble necks with a
// neighboring button simply by passing near it, the drag lens merges with
// the search circle on approach. Up to 8 extra shapes at 5 floats each
// (center.xy, size.xy, radius; negative radius = capsule) from float 36 on.
const MAX_SCENE_SHAPES: u32 = 8u;

fn scene_shape_sdf(coord: vec2<f32>, base: u32, dp_scale: vec2<f32>, s: f32) -> f32 {
    let center = vec2<f32>(get_float(base), get_float(base + 1u)) * dp_scale;
    let size = vec2<f32>(get_float(base + 2u), get_float(base + 3u)) * dp_scale;
    var radius = get_float(base + 4u) * s;
    if radius < 0.0 {
        radius = 0.5 * min(size.x, size.y);
    }
    return sd_round_rect(coord - center, size * 0.5, radius);
}

// Smooth subtraction (the carve twin of smin): shapes with the subtract
// sentinel punch a hole in the field — the growing menu droplet leaves its
// anchor button un-glassed (crisp, riding ON TOP) until it swallows it.
fn smax_sub(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return max(a, -b);
    }
    let h = clamp(0.5 - 0.5 * (a + b) / k, 0.0, 1.0);
    return mix(a, -b, h) + k * h * (1.0 - h);
}

fn strain_display_to_local(
    display_position: vec2<f32>,
    strain_axis: vec2<f32>,
    strain_along: f32,
    strain_across: f32,
) -> vec2<f32> {
    let strain_normal = vec2<f32>(-strain_axis.y, strain_axis.x);
    return strain_axis * (dot(display_position, strain_axis) / strain_along)
        + strain_normal * (dot(display_position, strain_normal) / strain_across);
}


fn primary_scene_distance(
    p_a: vec2<f32>,
    half_a: vec2<f32>,
    r_a: f32,
    smoothing: f32,
    strain_axis: vec2<f32>,
    strain_along: f32,
    strain_across: f32,
    ripple: GlassRipple,
) -> f32 {
    let strained_p = strain_display_to_local(
        p_a,
        strain_axis,
        strain_along,
        strain_across,
    );
    if !GLASS_CAPSULE_SMOOTHING_OFF & (smoothing > 0.0) {
        return smoothed_capsule_distance(strained_p, half_a, smoothing) * min(strain_along, strain_across);
    }

    var rounded_d = 0.0;
    if !GLASS_RIPPLE_OFF & (ripple.drop > 0.0) {
        let corner = drop_corner(ripple, half_a, strained_p, r_a, r_a * (1.0 + 0.28 * ripple.drop));
        rounded_d = sd_drop(strained_p, half_a, corner.y, min(corner.x, half_a.x));
    } else {
        rounded_d = sd_round_rect(strained_p, half_a, r_a);
    }
    if GLASS_ELLIPSE_BLEND_OFF {
        return rounded_d * min(strain_along, strain_across);
    }
    let ellipse_d = sd_ellipse_approx(strained_p, half_a);
    return mix(rounded_d, ellipse_d, clamp(select(get_float(110u), 0.0, GLASS_ELLIPSE_BLEND_OFF), 0.0, 1.0))
        * min(strain_along, strain_across);
}

// Waves on the outline. Lengths are in pixels, `turn` is radians per pixel.
struct GlassRipple {
    height: f32,
    turn: f32,
    phase: f32,
    finger: vec2<f32>,
    press: f32,
    // How much the glass takes the shape of a drop.
    drop: f32,
    // What tells this drop from every other one, two sets of four numbers from zero to one.
    lots: vec4<f32>,
    more: vec4<f32>,
    // Where the water in the glass ran to, from its middle, and how fast it runs. Zero at rest.
    slosh: vec4<f32>,
    // How far inside the outline the waves are felt, in pixels.
    reach: f32,
    lean: GlassLean,
}

// A finger anywhere on the screen. Every glass near it swells and turns its light towards it.
struct GlassLean {
    // From the center of the glass, in pixels.
    finger: vec2<f32>,
    // One over the square of its reach in pixels.
    falloff: f32,
    strength: f32,
    press: f32,
}

fn lean_at(lean: GlassLean, position: vec2<f32>) -> f32 {
    let away = position - lean.finger;
    return lean.strength * exp(-dot(away, away) * lean.falloff);
}

fn drop_lots(seed: f32, place: vec4<f32>) -> vec4<f32> {
    return fract((seed + place) * vec4<f32>(61.7, 43.3, 97.1, 79.9));
}

// How far one long side of a drop draws in at `along`, from -1 at one end to 1 at the other. It
// dips at a place of its own, one end hangs lower than the other and a slow wave runs over it.
fn drop_side(along: f32, lots: vec4<f32>, phase: f32) -> f32 {
    let off = (along - 1.1 * (lots.x - 0.5) - 0.09 * sin(phase + 6.2831853 * lots.y)) / mix(0.34, 0.74, lots.y);
    let dip = exp(-off * off) * mix(0.30, 0.66, lots.w);
    let slant = 0.5 + 0.5 * along * (2.0 * lots.z - 1.0);
    let wave = 0.5 + 0.5 * sin(along * mix(1.8, 4.8, lots.w) + 6.2831853 * lots.z - phase);
    return dip + 0.20 * slant + 0.14 * wave;
}

// How far a drop draws in at `position`. Water at rest has no two sides alike. A small or a square
// drop is almost round.
fn drop_pull(ripple: GlassRipple, half_size: vec2<f32>, position: vec2<f32>) -> f32 {
    let at = clamp(position / max(half_size, vec2<f32>(1.0)), vec2<f32>(-1.0), vec2<f32>(1.0));
    let top = drop_side(at.x, ripple.lots, ripple.phase);
    let bottom = drop_side(at.x, ripple.more, ripple.phase + 2.1);
    let long = mix(top, bottom, smoothstep(-0.8, 0.8, at.y));
    let left = drop_side(at.y, ripple.lots.zwxy, ripple.phase + 4.0);
    let right = drop_side(at.y, ripple.more.wzyx, ripple.phase + 1.0);
    let short = mix(left, right, smoothstep(-0.8, 0.8, at.x));
    let aspect = half_size.x / max(half_size.y, 1.0);
    // The tips stay where they are, or they would grow points.
    let tips = mix(vec2<f32>(1.0), at.yx * at.yx, smoothstep(vec2<f32>(0.5), vec2<f32>(1.0), abs(at)));
    let pull = long * tips.x * smoothstep(0.3, 1.8, aspect)
        + 0.6 * short * tips.y * smoothstep(0.25, 1.4, 1.0 / aspect);
    return pull * mix(0.24, 1.0, smoothstep(1.0, 1.7, max(aspect, 1.0 / aspect)));
}

// What the water that runs across the glass adds to the pull of a side: `ran` is how far it ran
// towards the side, `runs` its speed. The side that it runs to swells and the one that it leaves
// draws in by as much, in a belly of its own, and a wave follows along the side.
fn slosh_side(along: f32, ran: f32, runs: f32, lots: vec2<f32>) -> f32 {
    let off = (along - 0.9 * (lots.x - 0.5)) / 0.78;
    return -1.7 * ran * exp(-off * off) - 0.75 * runs * sin(mix(3.4, 5.6, lots.y) * along + 6.2831853 * lots.x);
}

// A round drop grows to an egg whose heavy end lies where its water ran.
fn round_slosh(ran: vec2<f32>, at: vec2<f32>) -> f32 {
    let along = dot(ran, at / max(length(at), 0.001));
    return 0.9 * (dot(ran, ran) - 2.0 * along * along) - 0.55 * along;
}

// How much more a drop draws in at `position` because its water runs. A side swells by the height of
// the waves at most.
fn slosh_pull(ripple: GlassRipple, half_size: vec2<f32>, position: vec2<f32>, pull: f32) -> f32 {
    let at = clamp(position / max(half_size, vec2<f32>(1.0)), vec2<f32>(-1.0), vec2<f32>(1.0));
    let side = smoothstep(vec2<f32>(0.0), vec2<f32>(0.9), abs(at)) * sign(at);
    let long = slosh_side(at.x, ripple.slosh.y * side.y, ripple.slosh.w * abs(side.y), ripple.lots.xy);
    let short = slosh_side(at.y, ripple.slosh.x * side.x, ripple.slosh.z * abs(side.x), ripple.more.xy);
    // Water that runs down leaves the upper end of the other two sides, and it draws both in.
    let ran = abs(ripple.slosh.yx) * abs(side);
    let shear = 0.45 * (ran.x + ran.y) - 0.9 * (ripple.slosh.y * at.y * abs(side.x) + ripple.slosh.x * at.x * abs(side.y));
    let aspect = half_size.x / max(half_size.y, 1.0);
    let change = mix(round_slosh(ripple.slosh.xy, at), long + short + shear, smoothstep(1.0, 1.6, max(aspect, 1.0 / aspect)));
    // A side draws in by less than the room between it and the words.
    let room = select(0.75, pull + 1.0, change < 0.0);
    return pull + sign(change) * room * (1.0 - exp(-abs(change) / room));
}

// The radii of the corner of a drop that holds `position`: along its long side and across. A drop
// that is round from top to bottom stays so.
fn drop_corner(ripple: GlassRipple, half_size: vec2<f32>, position: vec2<f32>, radius: f32, long: f32) -> vec2<f32> {
    let lots = vec4<f32>(ripple.lots.wy, ripple.more.xz);
    let ends = select(lots.xz, lots.yw, position.x > 0.0);
    let lot = select(ends.x, ends.y, position.y > 0.0);
    let flat = select(0.0, 0.10, radius < 0.96 * min(half_size.x, half_size.y));
    return vec2<f32>(long * mix(0.84, 1.10, lot), radius * (1.0 - flat * ripple.drop * fract(lot * 7.0)));
}

// How far the waves draw the outline in at `position`, from the glass's center. The waves of one
// edge run both ways, so their crests rise and sink instead of travelling. Each speed is a whole
// multiple of the phase, so a turn of the phase closes the loop. A pressed glass adds rings around
// the finger.
fn ripple_pull(ripple: GlassRipple, half_size: vec2<f32>, position: vec2<f32>) -> f32 {
    let swell = lean_at(ripple.lean, position) * (0.6 + 0.4 * ripple.lean.press);
    if ripple.drop >= 1.0 {
        return ripple.height * slosh_pull(ripple, half_size, position, drop_pull(ripple, half_size, position)) * (1.0 - swell);
    }
    let at = (position + half_size) * ripple.turn;
    let phase = ripple.phase;
    let along = sin(at.x + phase) + 0.6 * sin(1.7 * at.x - 2.0 * phase);
    let down = sin(1.2 * at.y - phase + 2.0) + 0.6 * sin(2.1 * at.y + 2.0 * phase);
    let rings = ripple.press * cos(2.0 * length(position - ripple.finger) * ripple.turn - 4.0 * phase);
    let waves = 0.5 + (along + down + 2.0 * rings) / (6.4 + 4.0 * ripple.press);
    let drop = slosh_pull(ripple, half_size, position, drop_pull(ripple, half_size, position));
    return ripple.height * mix(waves, drop, ripple.drop) * (1.0 - swell);
}

// Combined scene SDF: the primary shape smooth-unioned with every extra
// scene shape, with a low-frequency angular wobble that makes mid-flight
// shapes bubble like liquid. Wobble perturbs the distance field itself so
// coverage, normals and the lens all follow it.
struct GlassScene {
    center: vec2<f32>,
    half_a: vec2<f32>,
    r_a: f32,
    shape_count: u32,
    dp_scale: vec2<f32>,
    s: f32,
    glue: f32,
    wobble_amp: f32,
    wobble_phase: f32,
    bulge_amp: f32,
    bulge_dir: f32,
    strain_axis: vec2<f32>,
    strain_along: f32,
    strain_across: f32,
    tail_tip: vec2<f32>,
    tail_axis: vec2<f32>,
    tail_foot: vec2<f32>,
    tail_reach: f32,
    tail_radius: f32,
    ripple: GlassRipple,
}

// The direction of a tail's side: across its axis and back along it.
const TAIL_SIDE: vec2<f32> = vec2<f32>(0.6771, 0.7359);

// The distance to a card with a popover's tail, where `card` is the one to the
// card alone. The tail is a wedge with a round tip. An arc about `tail_foot`
// (across the axis and back from the tip) joins each side to the card's edge.
// In the sector of the arc the shape's nearest point lies on the arc, also far
// inside the card, so the lens bends around the foot without a crease. Where
// another edge of the card is nearer, the card alone counts.
fn with_tail(scene: GlassScene, coord: vec2<f32>, card: f32) -> f32 {
    let p = coord - scene.tail_tip;
    let across = abs(dot(p, vec2<f32>(-scene.tail_axis.y, scene.tail_axis.x)));
    let back = -dot(p, scene.tail_axis);
    let from_tip = vec2<f32>(across, back - scene.tail_radius);
    let wedge = select(
        dot(from_tip, vec2<f32>(TAIL_SIDE.y, -TAIL_SIDE.x)),
        length(from_tip),
        dot(from_tip, TAIL_SIDE) < 0.0,
    );
    let from_foot = vec2<f32>(across, back) - scene.tail_foot;
    let tails_edge = scene.tail_reach - back;
    let behind = select(
        card,
        card + from_foot.y - length(from_foot),
        (from_foot.x < 0.0) & (card < tails_edge + 0.5),
    );
    return select(
        behind,
        min(card, wedge - scene.tail_radius),
        dot(from_foot, TAIL_SIDE) <= 0.0,
    );
}

fn scene_sdf(scene: GlassScene, p_a: vec2<f32>) -> f32 {
    let coord = scene.center + p_a;
    let half_a = scene.half_a;
    let r_a = scene.r_a;
    let shape_count = scene.shape_count;
    let dp_scale = scene.dp_scale;
    let s = scene.s;
    let glue = scene.glue;
    let wobble_amp = scene.wobble_amp;
    let wobble_phase = scene.wobble_phase;
    let bulge_amp = scene.bulge_amp;
    let bulge_dir = scene.bulge_dir;
    let strain_axis = scene.strain_axis;
    let strain_along = scene.strain_along;
    let strain_across = scene.strain_across;

    // The inverse affine transform gives the exact deformed zero contour.
    // Scaling the returned distance by its smaller singular value keeps the
    // antialias/refraction bands conservative under strong strain.
    var d = primary_scene_distance(
        p_a,
        half_a,
        r_a,
        select(get_float(146u), 0.0, GLASS_CAPSULE_SMOOTHING_OFF) * s,
        strain_axis,
        strain_along,
        strain_across,
        scene.ripple,
    );
    if !GLASS_TAIL_OFF & (scene.tail_reach > 0.0) {
        d = with_tail(scene, coord, d);
    }
    // The flag gates the loop as well as zeroing its count: a GLSL compiler
    // pays for the loop at each of this function's dozen inlined calls
    // before it learns the count is zero. Chrome on a Mate 20 X linked a
    // glass program in 298 ms instead of 378.
    if !GLASS_SCENE_SHAPES_OFF {
        let count = min(shape_count, MAX_SCENE_SHAPES);
        for (var i = 0u; i < count; i = i + 1u) {
            let base = 36u + i * 5u;
            let d_i = scene_shape_sdf(coord, base, dp_scale, s);
            // Radius sentinel ≤ -2 marks a SUBTRACT shape (see smax_sub).
            if get_float(base + 4u) <= -2.0 {
                d = smax_sub(d, d_i, glue);
            } else {
                d = smin(d, d_i, glue);
            }
        }
    }
    if wobble_amp > 0.001 || bulge_amp > 0.001 {
        let theta = atan2(p_a.y, p_a.x);
        let lobes = sin(3.0 * theta + wobble_phase)
            + 0.6 * sin(5.0 * theta - 1.7 * wobble_phase)
            + 0.35 * sin(2.0 * theta + 2.3 * wobble_phase);
        d = d - wobble_amp * lobes * 0.5;
        // Viscous leading-edge redistribution. The focused cos^3 lobe has
        // angular mean 2/(3*pi); subtracting that mean pulls the remaining
        // perimeter inward by the same first-order volume the leading edge
        // gains, so the bulge cannot inflate the bubble.
        let align = max(cos(theta - bulge_dir), 0.0);
        let volume_neutral_lobe = align * align * align - 0.21220659;
        d = d - bulge_amp * volume_neutral_lobe;
    }
    // A drop has nothing to draw deep inside that the exact distance to its edge would change.
    if !GLASS_RIPPLE_OFF & (scene.ripple.height > 0.0) & (GLASS_LENS_OFF | (d > -scene.ripple.reach)) {
        d = d + ripple_pull(scene.ripple, half_a, p_a);
    }
    return d;
}

// Renderer-reserved slots 240..248: the composite's rounded clip in region
// pixels (rect, then the four corner radii), zero when unclipped; slot 254:
// the composite alpha. Applying both here lets the glass draw straight into
// the final pass instead of through a masked blit of its own texture.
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

@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    return glass_fs(input) * composite_coverage(input.uv) * get_float(254u);
}

// The adaptive backdrop tone curve (uniform 166) in place of tone and lift.
fn adaptive_tone() -> bool {
    return select(get_float(166u), 0.0, GLASS_TONE_CURVE_OFF) > 0.5;
}

// The pane blend amount (uniform 170); zero leaves the pane out.
fn pane_blend() -> f32 {
    return select(get_float(170u), 0.0, GLASS_PANE_OFF);
}

fn holding_tone(distance: f32) -> f32 {
    // With no attenuation the tone is exactly one; a raised flag says so.
    let attenuation = select(get_float(142u), 0.0, GLASS_HOLDING_OFF);
    if attenuation == 0.0 {
        return 1.0;
    }
    let extent = get_vec2(143u) * max(get_float(99u), 1.0);
    var holding = 1.0;
    if extent.y > extent.x {
        holding = smoothstep(extent.x, extent.y, -distance);
    }
    return 1.0 - attenuation * holding;
}

fn normal_cdf(value: f32) -> f32 {
    let x = abs(value);
    let t = 1.0 / (1.0 + 0.2316419 * x);
    let tail = 0.39894228 * exp(-0.5 * x * x) * t
        * (0.31938153 + t * (-0.35656378 + t * (1.7814779 + t * (-1.821256 + t * 1.3302745))));
    return select(tail, 1.0 - tail, value >= 0.0);
}

fn inset_shadow(scene: GlassScene, position: vec2<f32>, scale: f32, color: vec3<f32>) -> vec3<f32> {
    if GLASS_INSET_SHADOW_OFF | (get_float(163u) <= 0.0 || get_float(159u) <= 0.0) {
        return color;
    }
    let distance = scene_sdf(scene, position - vec2<f32>(0.0, get_float(161u) * scale))
        + get_float(162u) * scale;
    let radius = get_float(160u) * scale;
    let alpha = get_float(159u) * normal_cdf(distance / max(radius, 0.001));
    return mix(color, get_vec4(156u).rgb, alpha);
}

// `x` in [0, 1] rounded to the nearest half-precision value, as the native
// material samples luminance: exact integer arithmetic on its bits, dropping
// the 13 mantissa bits half precision lacks. `pack2x16float` would leave the
// rounding direction to the driver, and NVIDIA's rounds toward zero.
fn round_to_half(x: f32) -> f32 {
    return bitcast<f32>((bitcast<u32>(x) + 0x1000u) & 0xffffe000u);
}

fn backdrop_tone_curve(brightness: f32, foreground: f32) -> vec4<f32> {
    let half_brightness = round_to_half(clamp(brightness, 0.0, 1.0));
    let t = min(floor(32.0 * half_brightness + 0.25), 31.0) / 31.0;
    let dark = (foreground > 0.5 && t < 0.9) || t < 0.25;
    let black = max(0.1, t - 0.15);
    let white = min(t + 0.45, select(1.03, 0.9, dark));
    let fill = select(clamp(0.75 - 0.5 * t, 0.25, 0.6), clamp(0.25 + t / 2.8, 0.25, 0.5), dark);
    if pane_blend() > 0.0 {
        let amount = get_float(171u);
        let tint = 0.4 * min(amount, 0.5) + 0.6 * max(amount - 0.5, 0.0);
        return vec4<f32>((white - black) * (1.0 - tint), black * (1.0 - tint) + select(tint, 0.0, dark), 1.2 * (white - black) * (1.0 - tint), select(0.0, 1.0, dark));
    }
    return vec4<f32>((white - black) * (1.0 - fill), black * (1.0 - fill) + select(fill, 0.0, dark), 1.0 - fill, select(0.0, 1.0, dark));
}

fn apply_backdrop_tone(color: vec3<f32>, curve: vec4<f32>) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    return (color - vec3<f32>(luma)) * curve.z + vec3<f32>(luma * curve.x + curve.y);
}

fn adaptive_key_fill_color(color: vec3<f32>, curve: vec4<f32>) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let response = select(vec3<f32>(1.5, 0.1, 0.9), vec3<f32>(3.0, 1.35, 0.15), curve.w > 0.5);
    return clamp((color - vec3<f32>(luma)) * response.x + vec3<f32>(luma * response.y + response.z), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn adaptive_backdrop_tone_curve() -> vec4<f32> {
    let has_frost = select(get_float(91u), 0.0, GLASS_ADAPTIVE_FROST_OFF) > 0.0;
    let region = u[select(58u, 57u, has_frost)];
    let mean = textureLoad(input_texture, vec2<i32>(region.xy), 0);
    let luma = dot(mean.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) / max(mean.a, 0.001);
    return backdrop_tone_curve(luma, get_float(97u));
}

override GLASS_FACE_TONE_OFF: bool = false;

fn has_face_tone() -> bool {
    return (GLASS_FACE_TONE_MODE == 1)
        | ((GLASS_FACE_TONE_MODE < 0) & !GLASS_FACE_TONE_OFF & (get_float(180u) > 0.5));
}

fn transmission_tone(color: vec3<f32>, saturation: f32, contrast: f32, lift: f32, curve: vec4<f32>) -> vec3<f32> {
    if has_face_tone() {
        let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
        let tone = get_float(176u) + luma * (get_float(177u) - get_float(176u))
            - luma * luma * (1.0 - get_float(179u));
        return clamp(vec3<f32>(tone) + (color - vec3<f32>(luma)) * get_float(178u), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if adaptive_tone() {
        return apply_backdrop_tone(color, curve);
    }
    return apply_tone_and_lift(color, saturation, contrast, lift);
}

fn glass_fs(input: VertexOutput) -> vec4<f32> {
    let uv = input.uv;
    let map = map_of(region_extent());
    let material_activity = select(clamp(get_float(111u), 0.0, 1.0), 1.0, GLASS_PARTIAL_ACTIVITY_OFF);
    let optical_stage = select(get_float(147u), f32(GLASS_OPTICAL_STAGE), GLASS_OPTICAL_STAGE >= 0);
    let intermediate_stage = optical_stage == 1.0 || optical_stage == 2.0;
    let separate_content = select(get_float(174u), 0.0, GLASS_SEPARATE_CONTENT_OFF) > 0.5;

    // Effect layer pixel rect injected by the renderer at uniform slot 62
    // (x_offset, y_offset, width, height) in viewport pixels.
    let effect_rect = get_vec4(248u);
    let container_dp = get_vec2(0u);

    // Two geometry modes, keyed on the container-size uniform:
    // - explicit-rect (container > 0): the container is the node/effect area
    //   size in dp and every geometry uniform is dp — dividing the
    //   renderer-injected pixel rect by the container yields px-per-dp, so
    //   geometry lands correctly at ANY render scale (live density, robot
    //   captures at 1.0, fractional desktop scales). Morphing glass and the
    //   raw-effect demo API both use this.
    // - cover (container == 0): the glass covers the whole effect rect —
    //   geometry uniforms are px at the platform density; used by
    //   `Modifier::glass_effect`, whose node size is only known at render
    //   time.
    let cover_mode = container_dp.x <= 0.0 || container_dp.y <= 0.0;
    var dp_scale = vec2<f32>(1.0, 1.0);
    var s = 1.0;
    if !cover_mode {
        dp_scale = effect_rect.zw / max(container_dp, vec2<f32>(1.0));
        s = min(dp_scale.x, dp_scale.y);
    }
    var optical_scale = s;
    if cover_mode {
        optical_scale = max(get_float(99u), 1.0);
    }
    let gradient_extent = WCKSRD_GRADIENT_EXTENT_DP * optical_scale;
    let edge_extent = WCKSRD_EDGE_EXTENT_DP * optical_scale;

    // Fragment position in effect-local pixel coordinates

    var center: vec2<f32>;
    var rect_size: vec2<f32>;
    if cover_mode {
        rect_size = effect_rect.zw;
        center = rect_size * 0.5;
    } else {
        center = get_vec2(2u) * dp_scale;
        rect_size = get_vec2(4u) * dp_scale;
    }
    // An optical projection scales the whole glass about its center. The glass
    // is worked out at the fragment's place before the projection, and
    // `tex_size` pixels of the glass span the region, so a ray of the backdrop
    // grows with it. The uniform holds the inverse of the scale less one: zero
    // leaves every value as it is, and no fragment pays for a division.
    let spread = get_vec2(168u);
    let extent = logical_extent();
    let tex_size = extent + extent * spread;
    let coord = uv * tex_size - (effect_rect.xy + (effect_rect.xy + center) * spread);
    var corner_radius = get_float(6u) * s;
    if !GLASS_SEPARATE_CORNERS_OFF & cover_mode {
        let radii = get_vec4(2u);
        if any(radii > vec4<f32>(0.0)) {
            let top = select(radii.x, radii.y, coord.x >= center.x);
            let bottom = select(radii.w, radii.z, coord.x >= center.x);
            let radius = select(top, bottom, coord.y >= center.y);
            corner_radius = clamp(radius * s, 0.0, 0.5 * min(rect_size.x, rect_size.y));
        }
    }
    if corner_radius < 0.0 {
        // Capsule sentinel: the radius follows the smaller half-extent.
        corner_radius = 0.5 * min(rect_size.x, rect_size.y);
    }
    let highlight = get_float(11u);
    let refraction_depth = max(get_float(9u), 0.0);
    let tint_color = get_vec4(14u);
    let saturation = get_float(18u);
    let lift = get_float(20u);
    // Ordered-noise dither hides banding in the blurred gradients behind the
    // glass (±0.5/255 at uniform 21 = 1). It is hashed here, where little is
    // live: hashed beside the output, it held a Mali-G76 interior draw at 41
    // work registers where 32 fit, halving the threads a core keeps in flight.
    let dither = (hash12(floor(coord)) - 0.5) * (get_float(21u) / 255.0);
    var contrast = get_float(24u);
    if contrast <= 0.0 {
        contrast = 1.0;
    }
    // Liquid scene: float 30 = extra shape count (shapes at 36+, 5 floats
    // each); 31 = glue radius for the smooth union; 32/33 = wobble
    // amplitude px / phase.
    let shape_count = u32(max(select(get_float(30u), 0.0, GLASS_SCENE_SHAPES_OFF), 0.0));
    let glue = get_float(31u) * s;
    let wobble_amp = select(get_float(32u), 0.0, GLASS_WOBBLE_OFF) * s;
    let wobble_phase = get_float(33u);
    let bulge_amp = select(get_float(26u), 0.0, GLASS_WOBBLE_OFF) * s;
    let bulge_dir = get_float(27u);
    var strain_axis = select(get_vec2(106u), vec2<f32>(1.0, 0.0), GLASS_STRAIN_OFF);
    let strain_axis_length = length(strain_axis);
    if strain_axis_length > 0.001 {
        strain_axis = strain_axis / strain_axis_length;
    } else {
        strain_axis = vec2<f32>(1.0, 0.0);
    }
    var strain_along = select(get_float(108u), 1.0, GLASS_STRAIN_OFF);
    var strain_across = select(get_float(109u), 1.0, GLASS_STRAIN_OFF);
    if strain_along <= 0.0 || strain_across <= 0.0 {
        strain_along = 1.0;
        strain_across = 1.0;
    }
    let half_size = rect_size * 0.5;

    // SDF distance from combined scene (negative = inside)
    let p = coord - center;
    // Float 84 is the tail's reach (0 for none), 85 its tip radius and 86 the
    // radius of the arcs at its base; 76..79 hold its tip and the unit axis
    // toward the tip. An arc's centre lies its radius past the card's edge and
    // from the tail's side.
    let tail_reach = select(get_float(84u), 0.0, GLASS_TAIL_OFF) * s;
    let tail_radius = get_float(85u) * s;
    let base_radius = get_float(86u) * s;
    let foot_back = tail_reach - base_radius;
    let foot_across = (base_radius + foot_back * TAIL_SIDE.x + tail_radius * (1.0 - TAIL_SIDE.x)) / TAIL_SIDE.y;
    // Touch (uniforms 118-119 node-local dp, 120 intensity).
    let touch_strength = clamp(select(get_float(120u), 0.0, GLASS_TOUCH_OFF), 0.0, 1.0);
    let touch_px = get_vec2(118u) * select(dp_scale, vec2<f32>(optical_scale), cover_mode);
    // Ripple (uniform 12 height dp, 13 radians per dp, 10 phase, 87 the shape of a drop,
    // 217 the seed). A thin glass has low waves: they take a sixth of its thinner half at most, and a
    // third of a drop.
    let ripple = GlassRipple(
        min(select(get_float(12u), 0.0, GLASS_RIPPLE_OFF) * optical_scale, min(half_size.x, half_size.y) * mix(0.1667, 0.34, get_float(87u))),
        get_float(13u) / optical_scale, get_float(10u), touch_px - center, touch_strength,
        select(get_float(87u), 0.0, GLASS_RIPPLE_OFF),
        drop_lots(get_float(217u), vec4<f32>(0.13, 0.37, 0.61, 0.89)), drop_lots(get_float(217u), vec4<f32>(0.71, 0.29, 0.97, 0.43)),
        // Slosh (uniforms 19 and 25 where the water ran, 29 and 92 its speed).
        vec4<f32>(get_float(19u), get_float(25u), get_float(29u), get_float(92u)),
        wave_reach(half_size, optical_scale, vec4<f32>(get_float(19u), get_float(25u), get_float(29u), get_float(92u))),
        // Lean (uniforms 22-23 the finger on the surface in dp, 7 its strength, 8 its press).
        GlassLean(get_vec2(22u) * optical_scale - (input.position.xy - p),
            1.0 / (LEAN_REACH * LEAN_REACH * optical_scale * optical_scale), get_float(7u), get_float(8u)));
    let scene = GlassScene(center, half_size, corner_radius, shape_count, dp_scale, s,
        glue, wobble_amp, wobble_phase, bulge_amp, bulge_dir, strain_axis, strain_along, strain_across,
        get_vec2(76u) * dp_scale, get_vec2(78u), vec2<f32>(foot_across, foot_back), tail_reach, tail_radius, ripple);
    let d = scene_sdf(scene, p);
    let content_mask = (GLASS_CONTENT_MASK_MODE == 1) | ((GLASS_CONTENT_MASK_MODE < 0) & (select(get_float(112u), 0.0, GLASS_CONTENT_MASK_OFF) > 0.5));
    if !GLASS_LENS_OFF & ((GLASS_LENS_MODE == 1) | ((GLASS_LENS_MODE < 0) & (get_float(34u) > 0.0))) & !content_mask {
        // Read before any fragment leaves, or the quad has no slope.
        let slope = vec2<f32>(dpdx(d), dpdy(d));
        let place = DropPlace(map, uv, tex_size, p, d, slope / max(length(slope), 0.001), optical_scale);
        return drop_body(place, scene, tint_color, vec3<f32>(saturation, contrast, lift), material_activity, s);
    }
    let key_fill_height = select(get_float(135u), 0.0, GLASS_KEY_FILL_OFF) * select(max(get_float(99u), 1.0), optical_scale, get_float(141u) > 0.5);
    let key_fill = (GLASS_KEY_FILL_MODE == 1)
        | ((GLASS_KEY_FILL_MODE < 0) & !GLASS_KEY_FILL_OFF & (key_fill_height > 0.0));
    let dome_light = select(1.0, 0.0, key_fill);

    // wcKSRD's `smoothstep(0, 1, rb1)` is the material's coverage transition.
    // Premultiplied compositing against the untouched backdrop is equivalent
    // to the reference shader's final `mix(backdrop, lighting, transition)`.
    // A glass that its layer clips covers every fragment, so none leaves here.
    let layer_clipped = get_float(134u) > 0.5;
    if GLASS_SHADOW_OFF & GLASS_RING_SHADOW_OFF & GLASS_CONTOUR_HIGHLIGHT_OFF & (!intermediate_stage && !layer_clipped && d >= max(gradient_extent, 0.0)) {
        return vec4<f32>(0.0);
    }
    let inradius = max(min(half_size.x, half_size.y), 1.0);
    let refraction_mode = glass_refraction_mode();
    let surface_refraction = refraction_mode > 0.5 && refraction_mode < 1.5;
    let physical_refraction_scale = select(optical_scale, max(get_float(99u), 1.0), surface_refraction);
    let physical_refraction_depth = max(get_float(98u), 0.0) * physical_refraction_scale;
    let lens_refraction = max(
        select(
            inradius * refraction_depth,
            physical_refraction_depth,
            select(get_float(101u), 0.0, GLASS_PHYSICAL_REFRACTION_OFF) > 0.5,
        ),
        0.001,
    );
    // How far inside the edge any rim term still has weight: the meniscus
    // bands and their ramp, the border line, the surface rim, and the fold
    // band, each as wide as the code below makes it, plus a pixel.
    let guard_ramp = floored_band_width(lens_refraction * 0.25);
    let guard_border_ramp = max(lens_refraction / max(mix(16.0, 8.0, clamp(select(get_float(28u), 0.0, GLASS_RIM_STYLE_OFF), 0.0, 1.0)), 1.0), MIN_LINE_WIDTH_PX);
    let guard_fold = select(get_float(88u), 0.0, GLASS_FOLD_OFF) * optical_scale;
    let rim_reach = max(
        max(select(1.5 * gradient_extent + guard_ramp, 0.0, GLASS_RIM_STYLE_OFF), floored_band_width(gradient_extent)),
        max(max(edge_extent, MIN_LINE_WIDTH_PX) + guard_border_ramp, guard_fold),
    ) + 1.0;
    let in_rim = !GLASS_INTERIOR_GUARD | (d >= -rim_reach);
    let rounded_box = clamp(-d / lens_refraction, 0.0, 1.0);
    // Coverage AA rides the material's refraction band (wcKSRD's rb1·32).
    // A DRAINED lens (material activity 0) is a soft tint pool, not
    // defined glass: the reference's resting bar bubble edge fades over
    // ~8dp (bar_over_orange_purple) — a crisp resting edge doubles with
    // the pill's rim line into an onion contour. Activity sharpens the
    // edge back to the AA band as the lens rises.
    let rest_feather = 8.0 * (1.0 - get_float(175u)) * optical_scale;
    let coverage_ramp = floored_band_width(
        mix(rest_feather, lens_refraction / 32.0, material_activity),
    );
    let dome_coverage = select(
        smoothstep(0.0, 1.0, clamp(-d / coverage_ramp, 0.0, 1.0)),
        1.0,
        layer_clipped & (material_activity >= 1.0),
    );
    let coverage = select(dome_coverage, clamp(0.5 - d, 0.0, 1.0), key_fill);
    let optical_coverage = smoothstep(
        0.0,
        1.0,
        clamp(
            (gradient_extent - d) / floored_band_width(edge_extent),
            0.0,
            1.0,
        ),
    );
    let outer_coverage = select(optical_coverage * (1.0 - coverage), 0.0, key_fill);
    let surface_coverage = select(max(coverage, optical_coverage), coverage, key_fill);
    // A morphing glass node uses this same scene SDF as the alpha mask for
    // its foreground content. Keeping the mask in this shader guarantees
    // that blurred children and the refracted backdrop share one silhouette.
    if content_mask {
        return textureSampleLevel(input_texture, input_sampler, map_uv(map, uv), 0.0)
            * coverage
            * material_activity;
    }
    let resting_tint = get_vec4(113u);
    // A drained lens is FROSTED glass, not paint: the pane still transmits
    // the blurred backdrop it samples, washed with the resting tint. A
    // tint-only resting output reads as an opaque plank — stars behind a
    // resting bar simply vanished instead of glowing through the frost.
    let layered_surface = refraction_mode > 2.5;
    let resting_weight = select((1.0 - material_activity) * coverage, 0.0, layered_surface);
    // The untouched backdrop feeds only terms whose weight can be zero: the
    // resting frost, the band outside the face, the key fill and a drained
    // lens. A fragment where all of them vanish -- the face of a fully
    // active glass -- skips the fetch and lands on the same bits.
    let key_fill_lit = key_fill && highlight > 0.0 && -d < key_fill_height;
    let needs_plain = resting_weight > 0.0 || outer_coverage > 0.0 || material_activity <= 0.0;
    var plain_path = vec4<f32>(0.0);
    if needs_plain {
        plain_path = textureSampleLevel(input_texture, input_sampler, map_uv(map, uv), 0.0);
    }
    let resting_frost = plain_path * (1.0 - resting_tint.a)
        + vec4<f32>(resting_tint.rgb * resting_tint.a, resting_tint.a);
    let resting_output = resting_frost * resting_weight;
    let shadow_strength = clamp(select(get_float(102u), 0.0, GLASS_SHADOW_OFF), 0.0, 1.0);
    let shadow_color = vec3<f32>(get_float(183u), get_float(184u), get_float(185u));
    var shadow_alpha = 0.0;
    if shadow_strength > 0.0 {
        let shadow_offset = vec2<f32>(0.0, get_float(104u) * s);
        let shadow_p = p - shadow_offset;
        let shadow_d = scene_sdf(scene, shadow_p) - get_float(105u) * s;
        let shadow_blur = max(get_float(103u) * s, 1.0);
        shadow_alpha = (1.0 - smoothstep(-0.75, shadow_blur, shadow_d)) * shadow_strength;
    }
    let ring_color = get_vec4(187u);
    var ring_alpha = 0.0;
    if !GLASS_RING_SHADOW_OFF & (get_float(194u) > 0.5 && ring_color.a > 0.0) {
        let ring_distance = scene_sdf(scene, p - vec2<f32>(0.0, get_float(192u) * s)) - get_float(195u) * s;
        ring_alpha = ring_color.a * gaussian_stroke(ring_distance, get_float(193u) * s, get_float(191u) * s);
    }
    let surface_shadow = vec4<f32>(ring_color.rgb * ring_alpha, ring_alpha)
        + vec4<f32>(shadow_color * shadow_alpha, shadow_alpha) * (1.0 - ring_alpha);
    if material_activity <= 0.0 {
        let resting = select(resting_output, resting_frost * coverage, layered_surface);
        return select(resting, plain_path, intermediate_stage)
            + surface_shadow * (1.0 - surface_coverage);
    }
    let contour_height = select(get_float(196u), 0.0, GLASS_CONTOUR_HIGHLIGHT_OFF) * optical_scale;
    let contour_offset = get_float(197u) * optical_scale;
    let contour_band = select(0.0,
        clamp(-d - contour_offset + 0.5, 0.0, 1.0)
            * clamp(contour_offset + contour_height + d + 0.5, 0.0, 1.0),
        contour_height > 0.0);
    let contour_alpha = contour_band * clamp(select(get_float(198u), 0.0, GLASS_CONTOUR_HIGHLIGHT_OFF), 0.0, 1.0) * material_activity;
    if !intermediate_stage && surface_coverage <= 0.0 && contour_alpha <= 0.0 {
        return surface_shadow;
    }

    // Outward SDF normal (gradient) — the lens axis at this fragment. Deep in
    // the interior every term it feeds carries a zero band weight.
    let edge_lens = refraction_mode >= 1.5;
    let edge_reach = max(get_float(131u), 0.0) * optical_scale;
    let specular_height = select(get_float(205u), 0.0, GLASS_CONTOUR_HIGHLIGHT_OFF) * optical_scale;
    let in_specular = specular_height > 0.0 && -d < max(specular_height + 0.5, get_float(210u) * optical_scale);
    let dispersion_strength = clamp(select(get_float(95u), 0.0, GLASS_DISPERSION_OFF), 0.0, 2.0);
    let loupe_mode = select(get_float(80u), 0.0, GLASS_LOUPE_OFF);
    let index_spread = dispersion_strength * 0.22;
    var outward_normal = vec2<f32>(0.0);
    let needs_surface_normal = surface_refraction
        && (loupe_mode > 0.5
            || !GLASS_INSET_SHADOW_OFF
            || -d < max(lens_refraction * (1.0 + index_spread), 0.001));
    if (!key_fill && in_rim)
        || (!GLASS_FOLD_OFF && in_rim)
        || key_fill_lit
        || in_specular
        || contour_alpha > 0.0
        || needs_surface_normal
        || (edge_lens && -d < lens_refraction * 1.44)
    {
        let eps = 0.5;
        let d_dx = scene_sdf(scene, p + vec2<f32>(eps, 0.0));
        let d_dy = scene_sdf(scene, p + vec2<f32>(0.0, eps));
        let grad = vec2<f32>(d_dx - d, d_dy - d) / eps;
        let grad_len = length(grad);
        outward_normal = select(vec2<f32>(0.0), grad / grad_len, grad_len > 0.001);
    }
    var contour_color = vec3<f32>(0.0);
    if contour_alpha > 0.0 {
        let axis = vec2<f32>(cos(get_float(200u)), sin(get_float(200u)));
        let light = light_lobe(outward_normal, axis, get_float(201u));
        contour_color = vec3<f32>(clamp(0.5 + 0.5 * light + get_float(199u), 0.0, 1.0));
    }
    let contour_outside = vec4<f32>(contour_color * contour_alpha, contour_alpha)
        + surface_shadow * (1.0 - contour_alpha);
    if !intermediate_stage && surface_coverage <= 0.0 {
        return contour_outside;
    }

    // Refraction uses the wcKSRD source mapping. Loupe focus/magnification
    // are applied to that one path rather than selecting another optical
    // model.
    //
    // - LOUPE mode (uniform 80): the text-drag magnifier — a solid glass
    //   drop over an offset focus. ONE continuous mapping (shaders.txt):
    //   sample = focus + p·lens_scale/m — the magnified face, the
    //   descending-branch inversion at the rim and the rim line all come
    //   from the same displacement field, with no band boundaries.
    let rim_style = clamp(select(get_float(28u), 0.0, GLASS_RIM_STYLE_OFF), 0.0, 1.0);
    var refraction_curve = get_float(94u);
    if refraction_curve <= 0.0 {
        refraction_curve = 0.25;
    }
    // wcKSRD is authored with both the rounded box and optical origin at the
    // viewport midpoint. Components move that box, so translate the optical
    // origin with its live SDF center instead of refracting toward the screen.
    let sampling_position = select(p, outward_normal * inradius, surface_refraction);
    // Interactive lenses draw the reference's crisp ~1px rim line; surface
    // glass keeps its finer band. The loupe keeps the tight border — its
    // rim hugs bright content (selection accent, the handle dot) and the
    // wider band smears them along the caps.
    var edge_sharpness = mix(16.0, 8.0, rim_style);
    if loupe_mode > 0.5 {
        edge_sharpness = 16.0;
    }
    if edge_lens {
        edge_sharpness = 24.0;
    }
    var optical_sample = OpticalSample(clamp(-d / max(lens_refraction, 0.001), 0.0, 1.0), 0.0, 0.0);
    if !key_fill {
        optical_sample = wcksrd_optics(
            p,
            half_size,
            d,
            lens_refraction,
            gradient_extent,
            edge_extent,
            edge_sharpness,
            rim_style,
            in_rim,
        );
    }
    let interior = optical_sample.interior;

    let transmission_refraction = clamp(get_float(96u), 0.0, 1.0);
    // Uniform face magnification (uniform 89, dp-free ratio): the riding
    // lens projects its backdrop enlarged across the whole face. Blended by
    // the channel interior so the rim band keeps the wcKSRD edge mapping,
    // and applied outside the transmission attenuation — the face zoom is a
    // projection property, not an edge-refraction one. Pure displacement:
    // white stays white. The optical axis (uniform 128, dp offset from the
    // SDF center) can trail a leaning silhouette: the droplet's body leans
    // toward its travel side while its curvature apex stays over the content
    // it rides (the toggle thumb) — anchoring the magnification there keeps
    // the face filled by the ridden content instead of pulling in the well
    // beyond it.
    let optical_zoom = max(select(get_float(89u), 1.0, GLASS_ZOOM_OFF), 1.0);
    let zoom_anchor = get_vec2(128u) * dp_scale;
    // Displacement that translates the image without bending the ray (the
    // loupe's focus offset — optically a flat-slab shift). Translation does
    // not disperse; only the ray-bend components built per channel below
    // carry the chromatic split.
    var achromatic_displacement = vec2<f32>(0.0);
    var loupe_rim_softening = 0.0;
    var loupe_activity = 0.0;
    var loupe_magnification = 1.0;
    if loupe_mode > 0.5 {
        loupe_activity = clamp(get_float(90u), 0.0, 1.0);
        let focus_px = get_vec2(81u) * dp_scale;
        var m0 = get_float(83u);
        if m0 <= 0.0 {
            m0 = 1.0;
        }
        loupe_magnification = max(m0, 0.2);
        // The single wcKSRD field, centered on the offset focus: deep in the
        // face lens_scale = 1 and the whole interior shows the focus
        // neighbourhood magnified by m; toward the rim the SAME sweep that
        // shapes surface glass walks the sample back to the focus point,
        // replaying the content between them inverted — the drop optic's
        // bottom-edge wrap — with C1 continuity everywhere. The field
        // p·(lens_scale/m − 1) decomposes exactly into a pure magnification
        // p·(1/m − 1) plus the rim bend p·(lens_scale − 1)/m; only the bend
        // disperses (channel_lens_displacement), the magnified face stays
        // achromatic like the reference loupe glyphs.
        let lens_scale = sin(pow(interior, refraction_curve) * 1.57);
        let pure_zoom = p * (1.0 / loupe_magnification - 1.0);
        achromatic_displacement = (focus_px + pure_zoom) * loupe_activity;
        // Near the rim the sweep minifies the face text hard enough that
        // single sharp taps hit isolated white glyph pixels as round
        // specks (live report: "white dots"). The original shader blurs
        // inside the lens; here the blur fades in only over the
        // compression zone so the face keeps its Catmull-Rom crispness.
        let rim_compression = 1.0 - smoothstep(0.70, 0.95, lens_scale);
        loupe_rim_softening = 4.5 * optical_scale * rim_compression * loupe_activity;
    }

    // Interactive rim fold (uniform 88 = band depth in dp; zero = off):
    // a PURE displacement — the band replays the interior mirrored toward
    // the rim, the reference toggle's "U". No color terms ride on it, so
    // white surround mirrors white and colored tracks mirror themselves.
    let fold_depth_px = select(get_float(88u), 0.0, GLASS_FOLD_OFF) * optical_scale;
    var fold_displacement = vec2<f32>(0.0);
    var fold_absorb = 0.0;
    if loupe_mode <= 0.5 && fold_depth_px > 0.0 {
        let r_in_fold = max(0.5 * min(rect_size.x, rect_size.y), 1.0);
        let fold_band_start = clamp(1.0 - fold_depth_px / r_in_fold, 0.05, 0.95);
        let xr = 1.0 - clamp(-d / r_in_fold, 0.0, 1.0);
        if xr > fold_band_start {
            let crest_xr = fold_band_start + 0.3 * (1.0 - fold_band_start);
            let s_units = fold_source_units(xr, fold_band_start, crest_xr, 0.94, -1.0);
            let fold_tau = clamp(
                (xr - fold_band_start) / max(1.0 - fold_band_start, 0.001),
                0.0,
                1.0,
            );
            let fold_presence = smoothstep(0.0, 0.12, fold_tau);
            fold_displacement = outward_normal * (s_units - xr) * r_in_fold * fold_presence;
            // Grazing rays traverse the folded material twice: the return
            // darkens by the transmitted color itself near the rim (sage
            // doubles into its saturated turn line; white stays white).
            fold_absorb = smoothstep(0.62, 1.0, fold_tau) * 0.35;
        }
    }
    var base_displacement = channel_lens_displacement(
        sampling_position,
        half_size,
        d,
        lens_refraction,
        1.0,
        refraction_curve,
        transmission_refraction,
        optical_zoom,
        zoom_anchor,
        loupe_mode,
        loupe_activity,
        loupe_magnification,
        fold_displacement,
    );

    // wcKSRD owns source mapping and backdrop blur.
    let wcksrd_blur_radius = max(max(select(get_float(93u), 0.0, GLASS_OPTICAL_BLUR_OFF), 0.0), loupe_rim_softening);
    let transmission_field = EdgeLensRay(scene, sampling_position, half_size, d, lens_refraction, transmission_refraction, optical_zoom, zoom_anchor, outward_normal, edge_reach);
    if intermediate_stage {
        var displacement = edge_outer_displacement(transmission_field, sampling_position);
        if optical_stage == 2.0 {
            let return_depth = select(lens_refraction * (7.0 / 36.0), get_float(164u) * optical_scale, get_float(165u) > 0.5);
            displacement = scene_normal(scene, sampling_position) * (-edge_reach * (17.5 / 9.0))
                * circular_displacement_profile(-d, return_depth);
        }
        let source_uv = clamp(uv + displacement * transmission_refraction / tex_size, vec2<f32>(0.0), vec2<f32>(1.0));
        var source = textureSampleLevel(input_texture, input_sampler, map_uv(map, source_uv), 0.0);
        if optical_stage == 2.0 && get_float(172u) > 0.0 {
            let region = u[58];
            let blurred_map = map_of(region);
            let blurred = textureSampleLevel(input_texture, input_sampler, map_uv(blurred_map, source_uv), 0.0);
            source = mix(source, blurred, clamp(get_float(173u), 0.0, 1.0));
        }
        let original = textureSampleLevel(input_texture, input_sampler, map_uv(map, uv), 0.0);
        let gain = select(1.0, holding_tone(d), optical_stage == 2.0);
        var face = source.rgb * gain;
        if separate_content && optical_stage == 2.0 {
            var curve = vec4<f32>(1.0, 0.0, 1.0, 0.0);
            if adaptive_tone() {
                curve = adaptive_backdrop_tone_curve();
            }
            face = transmission_tone(face, saturation, contrast, lift * smoothstep(0.35, 1.0, interior), curve);
            face = material_tint(face, tint_color, tint_color.a);
        }
        return mix(original, vec4<f32>(face, source.a), clamp(0.5 - d, 0.0, 1.0));
    }
    if edge_lens {
        base_displacement = edge_face_displacement(transmission_field, sampling_position);
        if refraction_mode > 2.5 {
            let inner_reach = get_float(181u) * optical_scale;
            let inner_depth = get_float(182u) * optical_scale;
            let inner_position = sampling_position - scene_normal(scene, sampling_position)
                * inner_reach * transmission_refraction * circular_displacement_profile(-d, inner_depth);
            if edge_reach > 0.0 {
                base_displacement = inner_position
                    + edge_outer_displacement(transmission_field, inner_position) * transmission_refraction
                    - sampling_position;
            } else {
                base_displacement = inner_position - sampling_position;
            }
        }
    }
    let transmitted_path = sample_wcksrd_path(
        map,
        uv,
        tex_size,
        achromatic_displacement + base_displacement,
        wcksrd_blur_radius,
        loupe_mode > 0.5,
    );
    var pane_path = transmitted_path.rgb;
    if layered_surface {
        pane_path = mix(pane_path, resting_tint.rgb, resting_tint.a * (1.0 - material_activity));
    }
    if pane_blend() > 0.0 {
        let has_frost = select(get_float(91u), 0.0, GLASS_ADAPTIVE_FROST_OFF) > 0.0;
        let region = u[58u - u32(has_frost) - u32(adaptive_tone())];
        let still = !GLASS_PANE_STILL_OFF & (u[41].w > 0.5);
        let pane_displacement = select(achromatic_displacement + base_displacement, vec2<f32>(0.0), still);
        let blurred = sample_wcksrd_path(map_of(region), uv, tex_size, pane_displacement, 0.0, false).rgb;
        let amount = get_float(171u);
        let normal = mix(pane_path, blurred, amount);
        let dark = get_float(97u) > 0.5;
        let fill = select(max(normal, blurred), min(normal, blurred), dark);
        pane_path = mix(normal, fill, min(0.675 + 0.45 * amount, 0.9));
    }
    var rgb = inset_shadow(scene, sampling_position, optical_scale, pane_path);
    if ring_alpha > 0.0 {
        rgb = mix(rgb, ring_color.rgb, ring_alpha);
    }
    if edge_lens {
        let spectrum = edge_spectrum(lens_refraction, 13.132 * dispersion_strength * optical_scale, optical_scale);
        let spectral_opacity = spectral_presence(spectrum, d);
        if spectrum.step != 0.0 && spectral_opacity > 0.0 {
            let dispersed = sample_chromatic_edge_lens(map, uv, tex_size, transmission_field,
                spectrum);
            rgb = mix(rgb, dispersed, spectral_opacity);
        }
    }
    let coincident_rays = GLASS_INTERIOR_GUARD
        && -d / max(lens_refraction * (1.0 + index_spread), 0.001) >= 1.0;
    if !edge_lens && dispersion_strength > 0.0 && !coincident_rays {
        // Chromatic transmission as ONE continuous ray model: each channel
        // walks the SAME lens field at its own refractive index (blue bends
        // more than red, as in real glass). The index scales the ramp
        // length, so blue lands nearer the boundary limit — the compressed
        // re-image of the interior — than red, and the channels' whole
        // descending branches diverge across the rim band. On the face
        // every channel clamps to lens_scale 1 and the split self-cancels;
        // no band masks and no separate spectral path. Green rides the
        // already-sampled transmitted ray; everything downstream (fold
        // absorption, meniscus, ink recolor, tone) operates on the merged
        // chromatic transmission.
        let red_path = sample_wcksrd_path(
            map,
            uv,
            tex_size,
            achromatic_displacement + channel_lens_displacement(
                sampling_position,
                half_size,
                d,
                lens_refraction,
                1.0 - index_spread,
                refraction_curve,
                transmission_refraction,
                optical_zoom,
                zoom_anchor,
                loupe_mode,
                loupe_activity,
                loupe_magnification,
                fold_displacement,
            ),
            wcksrd_blur_radius,
            loupe_mode > 0.5,
        );
        let blue_path = sample_wcksrd_path(
            map,
            uv,
            tex_size,
            achromatic_displacement + channel_lens_displacement(
                sampling_position,
                half_size,
                d,
                lens_refraction,
                1.0 + index_spread,
                refraction_curve,
                transmission_refraction,
                optical_zoom,
                zoom_anchor,
                loupe_mode,
                loupe_activity,
                loupe_magnification,
                fold_displacement,
            ),
            wcksrd_blur_radius,
            loupe_mode > 0.5,
        );
        rgb = vec3<f32>(red_path.r, rgb.g, blue_path.b);
    }
    if fold_absorb > 0.0 {
        rgb = rgb * mix(vec3<f32>(1.0), rgb, fold_absorb);
    }
    // Ink recolor (uniforms 124..126 color, 127 strength): the lens itself
    // recolors the dark INK it transmits — the reference tab bubble shows
    // the icon beneath in the accent as a pure optical act. The mask keys
    // on transmitted luminance, so the light bar surface passes through
    // untouched and only glyph ink takes the color. This lives in the
    // MATERIAL: recoloring the elements instead refracts their accent
    // into smears around the bubble rim (live report).
    let ink_recolor_strength = clamp(select(get_float(127u), 0.0, GLASS_INK_OFF), 0.0, 1.0);
    if ink_recolor_strength > 0.0 {
        let ink_color = vec3<f32>(get_float(124u), get_float(125u), get_float(126u));
        let transmitted_luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        // Ink is content close to the THEME'S OWN glyph luma (uniform 97:
        // near-black on a light scheme, near-white on a dark one) rather
        // than content below a fixed absolute cutoff. An absolute cutoff
        // means "dark", which only glyphs are on a light bar; on a dark
        // scheme the whole backdrop behind the bar is dark too, not only
        // the glyphs, so it classified almost everything as ink and
        // recolored the lens solid instead of just the glyph it rides over.
        let foreground_luma = clamp(get_float(97u), 0.0, 1.0);
        let ink_departure = abs(transmitted_luma - foreground_luma);
        let ink_mask = 1.0 - smoothstep(0.18, 0.50, ink_departure);
        let face_ink = select(1.0, smoothstep(0.90, 1.0, interior), edge_lens);
        rgb = mix(rgb, ink_color, ink_mask * ink_recolor_strength * face_ink);
    }
    var alpha = transmitted_path.a;

    // Ambient light return direction (uniforms 122,123): screen-space unit
    // vector pointing from the light source THROUGH the glass — the rim
    // facing it carries the wide bright return glow, the rim facing the
    // source its crisp arc. Zero = unset -> the reference default (light
    // overhead, return at the bottom). Device attitude feeds this, rotating
    // every bevel arc in real time.
    var reflection_rgb = vec3<f32>(0.0);
    var bevel_reflection = 0.0;
    var rim_reflectivity = 1.0;
    var long_edge_specular = 0.0;
    var wcksrd_edge_light = 0.0;
    var bevel_light = 0.0;
    if !key_fill && in_rim {
        var light_return = get_vec2(122u);
        let light_return_len = length(light_return);
        if light_return_len < 0.001 {
            light_return = vec2<f32>(0.0, 1.0);
        } else {
            light_return = light_return / light_return_len;
        }
        let lens_light_direction = light_return;
        let lens_edge_incidence = 0.18
            + 0.82 * max(dot(outward_normal, lens_light_direction), 0.0);
        let meniscus_distance = d;
        let meniscus_core = pow(
            clamp(
                wcksrd_meniscus(meniscus_distance, lens_refraction, gradient_extent),
                0.0,
                1.0,
            ),
            6.0,
        );
        let face_meniscus = meniscus_core * coverage;
        let bevel_meniscus = optical_sample.edge_light;
        let long_edge_caustic = 0.18 + 0.82 * pow(abs(outward_normal.y), 1.5);
        let left_cap_absorption = pow(max(-outward_normal.x, 0.0), 2.0);
        let meniscus_transmission_axis = max(
            long_edge_caustic,
            left_cap_absorption,
        );
        let meniscus_absorption = clamp(get_float(100u), 0.0, 1.0);
        let meniscus_transmission_loss = face_meniscus
            * rim_style
            * (1.0 - lens_edge_incidence)
            * meniscus_transmission_axis
            * meniscus_absorption
            * 0.72 * dome_light;
        rgb = rgb * (1.0 - meniscus_transmission_loss);

        if !key_fill {
            let reflection_displacement = opposite_side_reflection_displacement(
                p,
                outward_normal,
                half_size,
                corner_radius,
            );
            let reflection_tangent = vec2<f32>(-outward_normal.y, outward_normal.x);
            let reflection_path = sample_tangent_path(
                map,
                uv,
                tex_size,
                reflection_displacement,
                reflection_tangent,
                gradient_extent * 1.5,
            );
            let reflection_path_length = length(reflection_displacement);
            let internal_reflection_extinction =
                0.097 * pow(1.0 - lens_edge_incidence, 2.0);
            let internal_reflection_transmittance = exp(
                -reflection_path_length / max(inradius, 1.0) * internal_reflection_extinction,
            );
            reflection_rgb = reflection_path.rgb * internal_reflection_transmittance;
        }
        let long_edge_return = 0.40 + 0.60 * pow(abs(outward_normal.y), 1.5);
        let meniscus_reflection = clamp(
            face_meniscus
                * long_edge_return
                * rim_style
                * 0.24,
            0.0,
            0.24,
        ) * select(1.0, 0.0, loupe_mode > 0.5) * dome_light;
        bevel_reflection = clamp(
            bevel_meniscus
                * long_edge_return
                * mix(0.035, 0.065, rim_style),
            0.0,
            0.08,
        ) * select(1.0, 0.0, loupe_mode > 0.5) * dome_light;
        rim_reflectivity = get_float(121u);
        if rim_reflectivity <= 0.0 {
            rim_reflectivity = 1.0;
        }
        rgb = mix(rgb, reflection_rgb, meniscus_reflection * rim_reflectivity);

        let inner_meniscus = clamp(
            wcksrd_meniscus(
                meniscus_distance + gradient_extent * 0.5,
                lens_refraction,
                gradient_extent,
            ),
            0.0,
            1.0,
        );
        long_edge_specular = inner_meniscus
            * pow(abs(outward_normal.y), 4.0)
            * lens_edge_incidence
            * highlight
            * rim_style
            * 0.24 * dome_light;
        rgb = rgb + vec3<f32>(long_edge_specular);
        alpha = max(alpha, long_edge_specular);

        let etalon_border_gain = rim_style * rim_reflectivity * 0.7;
        let wcksrd_edge_gain = max(
            mix(highlight, highlight * lens_edge_incidence, rim_style),
            etalon_border_gain,
        );
        wcksrd_edge_light = clamp(
            optical_sample.edge_light
                * wcksrd_edge_gain
                * mix(1.0, long_edge_caustic, rim_style),
            0.0,
            1.0,
        ) * dome_light;
        rgb = rgb + vec3<f32>(wcksrd_edge_light);
        alpha = max(alpha, wcksrd_edge_light);

        let bevel_source_axis = pow(max(dot(outward_normal, -light_return), 0.0), 2.5);
        let bevel_return_axis = pow(max(dot(outward_normal, light_return), 0.0), 1.8);
        let bevel_gain = max(
            highlight,
            0.18 * material_activity * (1.0 - clamp(rim_style, 0.0, 1.0)),
        );
        let surface_bevel_band = wcksrd_surface_rim(meniscus_distance, gradient_extent);
        let optical_bevel_band = wcksrd_meniscus(
            meniscus_distance,
            lens_refraction,
            gradient_extent,
        );
        let bevel_band = clamp(
            mix(surface_bevel_band, optical_bevel_band, rim_style),
            0.0,
            1.0,
        ) * coverage;
        let bevel_source_arc = bevel_band * bevel_source_axis * bevel_gain * 0.10;
        let bevel_return_glow = bevel_band * bevel_return_axis * bevel_gain * 0.62;
        bevel_light = clamp(bevel_source_arc + bevel_return_glow, 0.0, 0.60)
            * select(1.0, 0.0, loupe_mode > 0.5) * dome_light;
        alpha = max(alpha, bevel_light);
    }
    let wcksrd_face_light = clamp(optical_sample.face_light * highlight, 0.0, 0.35)
        * select(1.0, 0.0, loupe_mode > 0.5 || get_float(132u) > 0.5) * dome_light;
    rgb = rgb + vec3<f32>(wcksrd_face_light);
    alpha = max(alpha, wcksrd_face_light);
    // Tone pipeline: vibrancy first, then a gentle contrast pivot, then the
    // scheme lift. The lift is a SCREEN blend toward white (or a multiply
    // toward black when negative) — unlike an alpha-mix it keeps the ghosts
    // of what's behind the glass colored, which is what makes the material
    // read bright yet alive.
    // Tone: vibrancy, then a LUMA compression toward the mid pivot that
    // carries chroma unchanged — the reference dark menu blooms saturated
    // magenta out of a deep purple backdrop while dimming white through the
    // same law (menu-expand f_020); a per-channel pivot crushes exactly the
    // chroma that bloom needs.
    // Interactive lenses frost their face without bleaching the meniscus:
    // the target toggle keeps saturated green/cyan at the outer rise while
    // its recessed chamber approaches white. Surface glass uses uniform lift.
    let face_lift = select(
        mix(lift, lift * mix(0.18, 1.0, interior), rim_style),
        lift * smoothstep(0.35, 1.0, interior),
        edge_lens,
    );
    let uses_face_tone = has_face_tone();
    let needs_face_curve = adaptive_tone() && !separate_content && !uses_face_tone;
    var adaptive_curve = vec4<f32>(1.0, 0.0, 1.0, 0.0);
    if needs_face_curve {
        adaptive_curve = adaptive_backdrop_tone_curve();
    }
    if !separate_content {
        rgb = transmission_tone(rgb, saturation, contrast, face_lift, adaptive_curve);
    }

    // The wcKSRD interior ramp keeps an interactive lens clearer at its edge;
    // surface glass retains a uniform tint across its body.
    let optical_tint_alpha = tint_color.a * select(mix(1.0, interior, rim_style), 1.0, edge_lens);
    if !separate_content {
        rgb = material_tint(rgb, tint_color, optical_tint_alpha);
    }
    // The bevel's specular return, on the outermost surface of the glass.
    let specular_under = rgb;
    rgb = rgb + (vec3<f32>(1.0) - rgb) * bevel_light;

    // Touch glow: a pressed liquid surface concentrates saturation and a soft light in a radial
    // gradient UNDER THE FINGER — never a flat surface recolor. Saturation
    // of white is white and the light is a small screen-ish add, so bright
    // backdrops stay safe.
    if touch_strength > 0.0 {
        let requested_touch_radius = get_float(133u);
        let touch_reach = select(58.0, requested_touch_radius, requested_touch_radius > 0.0) * optical_scale;
        let spot = get_float(204u);
        if spot > 0.0 {
            rgb = floating_contact_light(rgb, distance(coord, touch_px), touch_reach, touch_strength, spot);
        } else {
            let touch_falloff =
                1.0 - smoothstep(0.0, touch_reach, distance(coord, touch_px));
            let glow = touch_falloff * touch_falloff * touch_strength * coverage;
            let touch_luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            rgb = mix(rgb, mix(vec3<f32>(touch_luma), rgb, 1.65), glow);
            rgb = rgb + vec3<f32>(0.09) * glow;
        }
    }

    // Adaptive frost (91 strength, 97 foreground luma) protects either
    // foreground polarity. The decision comes from a low-frequency backdrop
    // neighborhood and applies one local exposure correction to both the
    // background and its detail. A per-fragment decision classifies thin
    // light/dark backdrop glyphs as a new background polarity and inverts
    // them, even though the surrounding card already has safe contrast.
    let adaptive_frost = clamp(select(get_float(91u), 0.0, GLASS_ADAPTIVE_FROST_OFF), 0.0, 1.0);
    if adaptive_frost > 0.0 {
        let foreground_luma = clamp(get_float(97u), 0.0, 1.0);
        let adaptive_sample = sample_adaptive_neighborhood(
            map,
            uv,
            tex_size,
            achromatic_displacement + base_displacement,
            16.0 * optical_scale,
        );
        var adaptive_rgb = transmission_tone(
            adaptive_sample.rgb,
            saturation,
            contrast,
            face_lift,
            adaptive_curve,
        );
        adaptive_rgb = material_tint(adaptive_rgb, tint_color, optical_tint_alpha);
        let adaptive_luma = dot(adaptive_rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let separation = abs(adaptive_luma - foreground_luma);
        let contrast_need = 1.0 - smoothstep(0.38, 0.58, separation);
        let foreground_is_light = smoothstep(0.35, 0.65, foreground_luma);
        let target_luma = mix(0.82, 0.18, foreground_is_light);
        let correction = (target_luma - adaptive_luma) * adaptive_frost * contrast_need;
        rgb = clamp(rgb + vec3<f32>(correction), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if optical_stage != 3.0 {
        rgb *= holding_tone(d);
    }

    if contour_alpha > 0.0 {
        rgb = mix(rgb, contour_color, contour_alpha);
    }
    var key_fill_output = vec4<f32>(rgb, alpha) * coverage;
    if key_fill_lit {
        let angle = get_float(137u);
        let light_direction = vec2<f32>(cos(angle), sin(angle));
        let height = select(0.0, clamp(1.0 + get_float(136u) * d / key_fill_height, 0.0, 1.0), -d < key_fill_height);
        let light = height * abs(dot(outward_normal, light_direction))
            * clamp(highlight, 0.0, 1.0);
        var key_plain = plain_path.rgb;
        if !needs_plain {
            key_plain = textureSampleLevel(input_texture, input_sampler, map_uv(map, uv), 0.0).rgb;
        }
        let under = mix(key_plain, rgb, coverage);
        let luma = dot(under, vec3<f32>(0.2126, 0.7152, 0.0722));
        var reflected = clamp((under - vec3<f32>(luma)) * get_float(138u)
            + vec3<f32>(luma * get_float(139u) + get_float(140u)), vec3<f32>(0.0), vec3<f32>(1.0));
        if adaptive_tone() {
            var key_curve = adaptive_curve;
            if !needs_face_curve {
                key_curve = adaptive_backdrop_tone_curve();
            }
            reflected = adaptive_key_fill_color(under, key_curve);
        }
        let light_alpha = light * coverage;
        key_fill_output = vec4<f32>(rgb, alpha) * coverage * (1.0 - light_alpha)
            + vec4<f32>(reflected * light_alpha, light_alpha);
    }

    if in_specular {
        let reflection = specular_reflection(d, outward_normal, specular_height, optical_scale);
        let luma = dot(specular_under, vec3<f32>(0.2126, 0.7152, 0.0722));
        let color = clamp((specular_under - vec3<f32>(luma)) * get_float(212u)
            + vec3<f32>(luma * get_float(213u) + get_float(214u)), vec3<f32>(0.0), vec3<f32>(1.0));
        rgb = mix(rgb, color, reflection);
        key_fill_output = mix(key_fill_output, vec4<f32>(color, 1.0) * coverage, reflection);
    }

    rgb = rgb + vec3<f32>(dither);
    key_fill_output += vec4<f32>(vec3<f32>(dither) * key_fill_output.a, 0.0);

    // Premultiplied glass plus the shape-derived contact shadow. The shadow is
    // suppressed under the glass itself and therefore cannot darken its face.
    let face_output = vec4<f32>(rgb, alpha) * coverage;
    // The band outside the face: the backdrop with the rim's reflection and
    // light, in the order the face takes them. Its weight is zero across a
    // fully covered face, where the fma would return the face unchanged.
    var glass_output = face_output;
    if !key_fill && outer_coverage > 0.0 {
        var outer_rgb = mix(plain_path.rgb, reflection_rgb, bevel_reflection * rim_reflectivity);
        outer_rgb = outer_rgb + vec3<f32>(long_edge_specular);
        outer_rgb = outer_rgb + vec3<f32>(wcksrd_edge_light);
        if !separate_content {
            outer_rgb = transmission_tone(outer_rgb, saturation, contrast, lift * 0.18, adaptive_curve);
        }
        outer_rgb = outer_rgb + vec3<f32>(dither);
        glass_output = fma(vec4<f32>(outer_rgb, plain_path.a), vec4<f32>(outer_coverage), face_output);
    }
    let illumination = select(0.0, get_float(145u), d <= 0.0);
    return (select(glass_output, key_fill_output, key_fill) + vec4<f32>(vec3<f32>(illumination), 0.0)) * select(material_activity, 1.0, layered_surface)
        + resting_output
        + contour_outside * (1.0 - surface_coverage);
}
fn material_tint(rgb: vec3<f32>, tint: vec4<f32>, opacity: f32) -> vec3<f32> {
    var color = tint.rgb;
    if select(get_float(203u), 0.0, GLASS_TINT_TRANSMISSION_OFF) > 0.5 {
        let luma = clamp(dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
        color *= mix(get_float(202u), 1.0, luma);
    }
    let tinted = mix(rgb, color, opacity);
    let crossfade = select(get_float(215u), 0.0, GLASS_TINT_TRANSMISSION_OFF);
    if crossfade > 0.0 {
        let previous = get_vec4(216u);
        return mix(mix(rgb, previous.rgb, previous.a), tinted, crossfade - 1.0);
    }
    return tinted;
}

// The widest half of a drop that still bulges as a whole, dp.
const DROP_ROUND: f32 = 150.0;

// The light that a surface facing `normal` returns from two opposed lights on
// `axis`, each `spread` radians wide: cos(min(angle / spread, 1) * pi / 2). A
// parabola in the cosine of the angle takes its place, with the same value at
// both ends and the same slope where the light ends: it is exact for a spread
// of a quarter turn and stays within 0.004 for the others.
fn light_lobe(normal: vec2<f32>, axis: vec2<f32>, spread: f32) -> f32 {
    let end = min(spread, 1.5707963268);
    let phase = 1.5707963268 * end / spread;
    let level = max(cos(phase), 0.0);
    let reach = 1.0 / (1.0 - cos(end));
    let slope = 1.5707963268 * sin(phase) / (spread * sin(end) * reach);
    let facing = clamp((abs(dot(normal, axis)) - cos(end)) * reach, 0.0, 1.0);
    return level + facing * mix(slope, 1.0 - level, facing);
}
// How far the finger is felt, in dp.
const LEAN_REACH: f32 = 142.0;
const WATER_INDEX: f32 = 1.49;
// The light on the edge of a drop ends this many widths of the edge inside the outline.
const EDGE_LIGHT_REACH: f32 = 1.4;

struct DropPlace {
    map: RegionMap,
    uv: vec2<f32>,
    size: vec2<f32>,
    // From the center of the glass, in pixels.
    at: vec2<f32>,
    distance: f32,
    // The unit way out of the glass.
    axis: vec2<f32>,
    density: f32,
}

fn drop_tap(place: DropPlace, ray: vec2<f32>) -> vec4<f32> {
    let uv = clamp(place.uv + ray / place.size, vec2<f32>(0.0), vec2<f32>(1.0));
    let blur = max(select(get_float(93u), 0.0, GLASS_OPTICAL_BLUR_OFF), 0.0);
    if blur > 0.0 {
        return sample_wcksrd_path(place.map, place.uv, place.size, ray, blur, false);
    }
    return textureSampleLevel(input_texture, input_sampler, map_uv(place.map, uv), 0.0);
}

// The light on the edge of a drop, `depth` dp inside its outline. It lies on two thin lines: the
// outline and the far side of the bent edge, seen through the water. The inner one breaks up, runs
// out along the long sides and flares where a lamp stands: a pale one at the top left, golden ones
// in the other corners. The water between the two holds a little of the sky.
fn drop_edge(under: vec3<f32>, axis: vec2<f32>, depth: f32, width: f32, run: vec2<f32>, density: f32, ripple: GlassRipple, near: f32) -> vec3<f32> {
    let turn = 5.1 * axis.x - 3.7 * axis.y;
    // The light runs along the edge with the water.
    let ran = ripple.phase + 2.6 * (ripple.slosh.x + ripple.slosh.y) + 1.2 * (ripple.slosh.z + ripple.slosh.w);
    let flow = 0.5 + 0.5 * sin(0.045 * run.x + turn + ran + 6.2831853 * ripple.lots.x);
    let crumbs = 0.5 + 0.3 * sin(0.071 * run.x + 5.3 * axis.x + 7.9 * axis.y - ran + 6.2831853 * ripple.lots.y)
        + 0.2 * sin(0.117 * run.x - 3.1 * axis.x + 4.3 * axis.y + 6.2831853 * ripple.more.x);
    let corner = smoothstep(0.08, 0.85, 2.0 * abs(axis.x * axis.y));
    // The lamps swing towards the finger, never as far as to meet.
    let finger = ripple.lean.finger;
    let lean = 0.42 * ripple.lean.strength * finger / (length(finger) + 110.0 * density);
    let lamps = max(vec4<f32>(
        dot(axis, normalize(vec2<f32>(-0.72, -0.69) + lean)),
        dot(axis, normalize(vec2<f32>(-0.78, 0.62) + lean)),
        dot(axis, normalize(vec2<f32>(0.62, -0.78) + lean)),
        dot(axis, normalize(vec2<f32>(0.70, 0.71) + lean)),
    ), vec4<f32>(0.0));
    let near_lamps = lamps * lamps * lamps * lamps;
    let long = near_lamps * vec4<f32>(0.84, 1.25, 1.08, 0.92) * smoothstep(0.12, 0.95, crumbs) * (0.35 + 0.65 * smoothstep(0.0, 0.5, abs(axis.x)));
    let flare = pow(lamps, vec4<f32>(90.0)) * vec4<f32>(0.78, 0.78, 0.66 * flow, 0.66 * crumbs);
    let light = (long + flare) * (1.0 + 0.6 * near);
    let flares = dot(flare, vec4<f32>(1.0));

    let sky = vec3<f32>(0.10, 0.21, 0.26) * max(1.1 * exp(-max(depth, 0.0) / (0.62 * width)) - 0.115, 0.0);
    var rgb = under + sky * (1.0 - under);
    let from_line = depth - width * (0.36 + 0.16 * corner + 0.08 * flow + 0.10 * near);
    let thick = 0.44 + 0.46 * max(max(long.x, long.y), max(long.z, long.w)) + 0.55 * flares;
    let line = exp(-from_line * from_line / (thick * thick));
    let glow = 0.20 * smoothstep(-0.5, 0.5, from_line) * max(1.08 * exp(-max(from_line, 0.0) / (0.36 * width)) - 0.09, 0.0);
    let amount = max(dot(light, vec4<f32>(1.0)), 0.001);
    // Over bright water the light is white.
    let day = smoothstep(0.45, 0.75, dot(under, vec3<f32>(0.2126, 0.7152, 0.0722)));
    let hue = mix(vec3<f32>(1.0, 0.83, 0.51), vec3<f32>(1.0, 0.95, 0.85), light.x / amount);
    rgb = mix(rgb, mix(hue, vec3<f32>(1.0), day), min(amount * (line + glow), 0.94));
    let from_rim = (depth - 0.75) / 0.62;
    let rim = exp(-from_rim * from_rim) * (0.42 + 0.46 * corner * (0.45 + 0.55 * flow));
    return mix(rgb, mix(vec3<f32>(0.60, 0.74, 0.75), mix(vec3<f32>(1.0, 0.93, 0.79), vec3<f32>(1.0), day), corner), rim);
}

// The width of the edge that curves away, in pixels.
fn drop_width(half_size: vec2<f32>, density: f32) -> f32 {
    return max(min(min(half_size.x, half_size.y) * 0.36, select(get_float(34u), 0.0, GLASS_LENS_OFF) * density), 1.0);
}

// The light of the edge and the deepest wave fit in this many pixels. Water that runs, `slosh`, draws
// a side in further. A glass without a lens has no such end.
fn wave_reach(half_size: vec2<f32>, density: f32, slosh: vec4<f32>) -> f32 {
    if GLASS_LENS_OFF | (get_float(34u) <= 0.0) {
        return 1.0e6;
    }
    let deepest = 1.15 + min(3.8 * dot(abs(slosh), vec4<f32>(1.0)), 0.75);
    let waves = select(get_float(12u), 0.0, GLASS_RIPPLE_OFF) * density;
    return EDGE_LIGHT_REACH * drop_width(half_size, density) + deepest * waves;
}

// A drop and its shadow. The shadow falls a little below the drop, and its distance follows from the
// one to the drop.
fn drop_body(place: DropPlace, scene: GlassScene, tint: vec4<f32>, tone: vec3<f32>, activity: f32, scale: f32) -> vec4<f32> {
    let edge = select(clamp(0.5 - place.distance, 0.0, 1.0), 1.0, get_float(134u) > 0.5) * activity;
    if edge >= 1.0 {
        return drop_face(place, scene, tint, tone);
    }
    let strength = clamp(select(get_float(102u), 0.0, GLASS_SHADOW_OFF), 0.0, 1.0);
    let below = place.distance - (place.axis.y * get_float(104u) + get_float(105u)) * scale;
    let shadow = (1.0 - smoothstep(-0.75, max(get_float(103u) * scale, 1.0), below)) * strength;
    let shore = drop_shore(vec4<f32>(vec3<f32>(get_float(183u), get_float(184u), get_float(185u)) * shadow, shadow), place.distance / place.density);
    if edge <= 0.0 {
        return shore;
    }
    return drop_face(place, scene, tint, tone) * edge + shore * (1.0 - edge);
}

// The water right outside a drop lies in its shade, `distance` dp from it.
fn drop_shore(shadow: vec4<f32>, distance: f32) -> vec4<f32> {
    let shade = 0.34 * min(get_float(75u), 1.0) * exp(-max(distance, 0.0) / 1.1);
    return vec4<f32>(shadow.rgb * (1.0 - shade), shadow.a + shade * (1.0 - shadow.a));
}

// How much of its lens the face of a drop keeps on each axis. A wide drop lies flat as a puddle
// does, or its edge would show a second copy of what passes under it.
fn drop_bulk(half_size: vec2<f32>, density: f32) -> vec2<f32> {
    let round = min(vec2<f32>(1.0), DROP_ROUND * density / max(half_size, vec2<f32>(1.0)));
    return round * round;
}

// A drop of water. Its edge curves away over the width of the lens (uniform 34, dp) and bends the
// backdrop through its thickness (35, dp). Its face is a weak lens too (74). It mirrors what lies
// under its other side the more, the further it turns away. It dims what is bright behind it (218).
// Lamps shine on its edge (75). Under a finger the face tilts and the lamps move.
fn drop_face(place: DropPlace, scene: GlassScene, tint: vec4<f32>, tone: vec3<f32>) -> vec4<f32> {
    let half_a = scene.half_a;
    let bulge = get_float(74u);
    let axis = place.axis;
    let width = drop_width(half_a, place.density);
    let rise = clamp(1.0 + place.distance / width, 0.0, 1.0);
    let near = lean_at(scene.ripple.lean, place.at);
    let press = scene.ripple.lean.press;
    let away = (place.at - scene.ripple.lean.finger) / place.density;

    var tilt = axis * (0.93 * rise * rise)
        + place.at / max(half_a, vec2<f32>(1.0)) * 0.097 * bulge
        + away * 0.0025 * near * (1.0 + press);
    tilt *= min(1.0, 0.99 / max(length(tilt), 0.001));
    let normal = vec3<f32>(tilt, sqrt(1.0 - dot(tilt, tilt)));
    let into = vec3<f32>(0.0, 0.0, -1.0);
    let bent = refract(into, normal, 1.0 / WATER_INDEX);
    let thickness = min(half_a.y * 1.5, get_float(35u) * place.density);
    let ray = thickness * bent.xy / max(-bent.z, 0.001)
        - (place.at * (0.041 + 0.06 * bulge) * drop_bulk(half_a, place.density) + scene.ripple.slosh.xy * 7.0 * place.density) * (1.0 - rise * rise);
    let through = drop_tap(place, ray);
    var rgb = through.rgb;
    if rise > 0.0 {
        let split = ray * (0.010 + 0.026 * rise * rise);
        rgb = vec3<f32>(drop_tap(place, ray + split).r, rgb.g, drop_tap(place, ray - split).b);
        let across = drop_tap(place, reflect(into, normal).xy * half_a * 0.9 - place.at).rgb;
        rgb = mix(rgb, across, 0.039 + 0.58 * pow(1.0 - normal.z, 3.0));
    }
    let bright = max(rgb.r, max(rgb.g, rgb.b));
    rgb *= 1.0 - 0.72 * get_float(218u) * smoothstep(0.24, 0.80, bright);
    rgb = transmission_tone(rgb, tone.x, tone.y, tone.z, vec4<f32>(1.0, 0.0, 1.0, 0.0));
    rgb = material_tint(rgb, tint, tint.a);
    let depth = -place.distance / place.density;
    let edge_width = width / place.density;
    if depth < EDGE_LIGHT_REACH * edge_width {
        let lit = drop_edge(rgb, axis, depth, edge_width, place.at / place.density, place.density, scene.ripple, near);
        rgb = mix(rgb, lit, get_float(75u));
    }
    rgb += vec3<f32>(0.68, 0.93, 1.0) * 0.082 * near * (1.0 + press);
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0) * through.a;
}

fn specular_reflection(d: f32, normal: vec2<f32>, height: f32, scale: f32) -> f32 {
    let axis = vec2<f32>(cos(get_float(206u)), sin(get_float(206u)));
    let sharp_angle = pow(light_lobe(normal, axis, get_float(207u)), get_float(208u));
    let sharp = clamp(height + d + 0.5, 0.0, 1.0) * sharp_angle;
    let diffuse_angle = light_lobe(normal, axis, get_float(211u));
    let inward = clamp(1.0 + d / (get_float(210u) * scale), 0.0, 1.0);
    let diffuse = clamp(get_float(209u), 0.0, 1.0) * inward * inward * inward * inward * diffuse_angle;
    return max(sharp, diffuse);
}
