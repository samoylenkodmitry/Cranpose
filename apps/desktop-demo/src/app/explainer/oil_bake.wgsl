// The oil painting of a page, after `noise.wgsl`. It paints the page once:
// primed linen, a few layers of knife and brush strokes for the blue
// ground, then the letters loaded on with short strokes that follow them.
// The strokes of a point are worked out from the top one down, until they
// hide what lies beneath.
// Its input is the page drawn in key colours on black, which say what lies
// where:
//
//   red at `INK` alpha      the headline's letters
//   yellow at `INK` alpha   the headline's orange word
//   green at `INK` alpha    the small type and its links
//   blue                    a selection; its letters show through it
//   grey `SLAB`             the button's slab, its label in grey `LABEL`
//
// It writes the paint's colour, and in alpha its thickness: `oil_light.wgsl`
// lights that relief each frame. The layer that holds the input keeps the
// painting until the page changes, so the strokes are worked out once.
//
// Lengths are in the page's unit u. Uniforms: 0 = logical pixels per u,
// 1 = the headline's size in u, 2 = the small type's size in u, 3 = the
// button's look (0 at rest, 1 under the pointer, 2 pressed); 4..7 = the
// headline's top and bottom, the small type's top and bottom in u; 8 = the
// small type's right edge in u; 12..15 = the rows of the headline and those of
// the small type, in shares of the page's height; from 16 on = the colours of
// the paints, four numbers for each.

const INK: f32 = 0.6;
const SLAB: f32 = 0.2;
const LABEL: f32 = 0.1;
// Thickness is stored as `HEIGHT_FLOOR` plus its share of `MAX_HEIGHT`: no
// pixel of the painting is transparent.
const HEIGHT_FLOOR: f32 = 0.04;
const MAX_HEIGHT: f32 = 14.0;
const PI: f32 = 3.14159265;
const KNIFE: f32 = 0.0;
// How far from the middle of a stroke its edge may wander, in widths.
const EDGE: f32 = 0.556;
// The kinds of the ground's coats.
const PRIMER: i32 = 0;
const UNDERPAINTING: i32 = 1;
const SWEEPS: i32 = 2;
const BODY: i32 = 3;
const ACCENTS: i32 = 4;

// The paint of a point as far as it is known, from the top down.
struct Paint {
    color: vec3<f32>,
    height: f32,
    // How much of the colour and of the relief beneath still shows.
    shows: vec2<f32>,
}

// A coat of the ground: one stroke to a cell of a grid.
struct Coat {
    kind: i32,
    // Which hashes its strokes take.
    hashes: f32,
    // The cells' size, and how many of them the grid is moved by.
    cell: vec2<f32>,
    shift: vec2<f32>,
    // How far its longest stroke reaches from its middle.
    reach: f32,
    // The least length and width of a stroke, and how much more it may have.
    length: vec2<f32>,
    width: vec2<f32>,
    // How far a stroke may turn from its way, how many go the other way, and
    // how much it bends.
    turn: f32,
    back: f32,
    bend: f32,
}

// Where a point lies on a stroke, and the stroke's size.
struct Touch {
    across: f32,
    along: f32,
    width: f32,
    length: f32,
    seed: f32,
}

// What the brush carries for a stroke.
struct Load {
    tool: f32,
    colors: vec2<f32>,
    dryness: f32,
    thickness: f32,
}

var<private> page_size: vec2<f32>;
var<private> unit: f32;
var<private> stage: vec2<f32>;
var<private> texels_per_unit: f32;
var<private> head_band: vec2<f32>;
var<private> body_band: vec2<f32>;
var<private> body_right: f32;
// A narrow page takes smaller strokes.
var<private> stroke_scale: f32;
// What every stroke over the point meets: how it catches on the weave of the
// linen, how the ground heaves, and how far inside the ground's margin the
// point is.
var<private> catches_here: f32;
var<private> heaves_here: f32;
var<private> margin_here: f32;

fn get_float(index: u32) -> f32 {
    return u[index / 4u][index % 4u];
}

// The colours of the paints: 0..7 the blues of the ground, 8..10 the primer,
// 11..14 the whites of the letters, 15..19 cadmium orange.
fn palette(index: f32) -> vec3<f32> {
    return u[4u + u32(index)].xyz;
}

// One of four by the hash `h`. An Adreno 650 takes the wrong component of a
// vector by an index that differs between pixels, so this selects.
fn pick(choices: vec4<f32>, h: f32) -> f32 {
    let half = select(choices.xy, choices.zw, h >= 0.5);
    return select(half.x, half.y, fract(h * 2.0) >= 0.5);
}

// Four hashes of a point at once.
fn hash4(p: vec2<f32>) -> vec4<f32> {
    var q = fract(p.xyxy * vec4<f32>(0.1031, 0.1030, 0.0973, 0.1099));
    q += dot(q, q.wzxy + 33.33);
    return fract((q.xxyz + q.yzzw) * q.zywx);
}

fn gauss(x: f32) -> f32 {
    return exp(-x * x);
}

// `paint` with a layer under it. Each one covers a touch more than its share,
// so a few of them hide the rest.
fn under(paint: Paint, color: vec3<f32>, cover: f32, height: f32, height_cover: f32) -> Paint {
    let covers = vec2<f32>(cover, height_cover);
    let shows = max(paint.shows * (1.0 - covers) - vec2<f32>(0.02, 0.10) * covers, vec2<f32>(0.0));
    let share = paint.shows - shows;
    return Paint(paint.color + color * share.x, paint.height + height * share.y, shows);
}

fn hides_all(paint: Paint) -> bool {
    return paint.shows.x + paint.shows.y <= 0.0;
}

// ---- the page in key colours

fn key_at(point: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(input_texture, input_sampler, point * unit / page_size, 0.0);
}

// Whether the colour is the slab or its label: their greys have equal
// channels.
fn grey(c: vec4<f32>) -> f32 {
    let spread = max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
    return (1.0 - step(0.03, spread)) * step(0.03, c.r) * (1.0 - step(0.27, c.r));
}

fn head_ink(c: vec4<f32>) -> f32 {
    return clamp(c.r / INK, 0.0, 1.0) * (1.0 - grey(c));
}

fn accent_ink(c: vec4<f32>) -> f32 {
    return clamp(min(c.r, c.g) / INK, 0.0, 1.0) * (1.0 - grey(c));
}

fn body_ink(c: vec4<f32>) -> f32 {
    return clamp((c.g - c.r) / INK, 0.0, 1.0) * (1.0 - grey(c));
}

// A selection is blue behind the letters; the letters on it let some blue
// through, so selected ink shows blue too.
fn selected(c: vec4<f32>) -> f32 {
    return smoothstep(0.2, 0.35, c.b) * (1.0 - grey(c));
}

fn label_ink(c: vec4<f32>) -> f32 {
    return grey(c) * clamp((SLAB - c.r) / (SLAB - LABEL), 0.0, 1.0);
}

// ---- the canvas

// Plain weave linen. x: height of the thread on top, y: 1 on a warp thread.
fn linen(p: vec2<f32>) -> vec2<f32> {
    let pitch = 3.3;
    let q = p + 1.1 * vec2<f32>(value_noise(p / 47.0) - 0.5, value_noise(p / 39.0 + 30.0) - 0.5);
    let cell = floor(q / pitch);
    let f = fract(q / pitch) - 0.5;
    let thread = vec2<f32>(hash(vec2<f32>(cell.x, 3.0)), hash(vec2<f32>(cell.y, 9.0)));
    let warp_width = 0.40 + 0.13 * thread.x + 0.1 * (value_noise(vec2<f32>(cell.x * 3.7, q.y / 60.0)) - 0.5);
    let weft_width = 0.40 + 0.13 * thread.y + 0.1 * (value_noise(vec2<f32>(q.x / 60.0, cell.y * 3.7)) - 0.5);
    let over_under = (abs(cell.x + cell.y) % 2.0) * 2.0 - 1.0;
    let warp = sqrt(max(0.0, 1.0 - f.x * f.x / (warp_width * warp_width)))
        * (0.62 + 0.38 * over_under * cos(f.y * PI));
    let weft = sqrt(max(0.0, 1.0 - f.y * f.y / (weft_width * weft_width)))
        * (0.62 - 0.38 * over_under * cos(f.x * PI));
    return vec2<f32>(max(warp, weft), step(weft, warp));
}

fn canvas(paint: Paint, p: vec2<f32>, weave: vec2<f32>) -> Paint {
    let shows = smoothstep(0.6, 1.05, texels_per_unit);
    var color = mix(vec3<f32>(0.56, 0.50, 0.42), vec3<f32>(0.75, 0.69, 0.60), mix(0.6, weave.x, shows));
    color *= 0.93 + 0.14 * value_noise(p / vec2<f32>(3.0, 46.0) + weave.y * 40.0);
    color = mix(color, color * vec3<f32>(0.98, 0.96, 0.93), weave.y);
    return under(paint, color, 1.0, weave.x * 0.8 * shows + 0.2 * value_noise(p / 9.0), 1.0);
}

// Paint as a loaded brush leaves it. x: ridges across the stroke, y: the
// coarse clumps alone.
fn bristle(across_in: f32, along: f32, seed: f32) -> vec2<f32> {
    let across = across_in + 2.2 * (value_noise(vec2<f32>(along / 48.0, seed * 3.1)) - 0.5)
        + 0.9 * (value_noise(vec2<f32>(along / 17.0, seed * 5.7)) - 0.5);
    let shift = seed * 61.7;
    let clump = value_noise(vec2<f32>(across / 8.5 + shift, along / 150.0 + seed));
    let hair = value_noise(vec2<f32>(across / 3.1 - shift, along / 74.0));
    let crest = 1.0 - abs(2.0 * hair - 1.0);
    // Pixels that are wide on the canvas show no finer ridges.
    let show_fine = smoothstep(0.9, 1.7, texels_per_unit);
    var fine = 0.5;
    if (show_fine > 0.0) {
        fine = mix(0.5, value_noise(vec2<f32>(across / 1.45 + shift * 2.0, along / 40.0)), show_fine);
    }
    let ridges = 0.42 * clump + 0.24 * hair + 0.2 * crest + 0.14 * fine;
    return vec2<f32>(clamp(ridges, 0.0, 1.0), clump);
}

// ---- the ground

// The strokes swirl round a point far below the picture, and lie down
// level near the small type and toward the bottom edge.
fn flow(p: vec2<f32>) -> f32 {
    let swirl = vec2<f32>(stage.x * 0.30, stage.y * 2.15);
    // The picture lies above that point, so the turn stays under half a circle.
    let angle = atan((p.x - swirl.x) / (swirl.y - p.y))
        + 0.42 * sin(p.x / 260.0 + p.y / 190.0 + 1.2) + 0.25 * sin(p.x / 150.0 - p.y / 120.0);
    let near_bottom = clamp((stage.y - 40.0 - p.y) / 170.0, 0.0, 1.0);
    let near_type = min(1.0, abs(p.y - (body_band.x - 10.0)) / 130.0 + 0.12);
    return angle * (0.18 + 0.82 * near_bottom * near_type);
}

fn behind_small_type(p: vec2<f32>) -> bool {
    return (p.y > body_band.x - 44.0) & (p.y < body_band.y + 40.0)
        & (p.x < max(stage.x - 60.0, body_right + 60.0));
}

// How far inside the ragged margin the paint keeps from the canvas's
// edges a point is: the linen shows at the border.
fn inside_margin(p: vec2<f32>, seed: f32) -> f32 {
    // A point past the margin's widest place needs no more.
    let least = min(min(p.x, stage.x - p.x) - 56.0, min(p.y - 38.0, stage.y - 72.0 - p.y));
    if (least > 17.0) {
        return least;
    }
    let side = 30.0 + 26.0 * value_noise(vec2<f32>(p.y / 90.0, seed));
    let top = 22.0 + 16.0 * value_noise(vec2<f32>(p.x / 120.0, seed + 3.0));
    let bottom = 46.0 + 26.0 * value_noise(vec2<f32>(p.x / 140.0, seed + 7.0));
    return min(min(p.x - side, stage.x - side - p.x), min(p.y - top, stage.y - bottom - p.y));
}

// Lays a stroke of a coat under `paint` where `at` lies on it.
fn lay(paint: Paint, at: Touch, load: Load) -> Paint {
    let x = at.across;
    let s = at.along;
    let width = at.width;
    let len = at.length;
    let seed = at.seed;
    let is_knife = 1.0 - step(0.5, load.tool);
    let across = abs(x) / (width * 0.5);
    let side = step(0.0, x);

    // The two long edges wander each on its own, with rough stretches. A ridge
    // is pushed out along them. The middle has neither.
    var cover = 1.0;
    var ridge = 0.0;
    if (across > 0.5) {
        let s_warped = s + 26.0 * (value_noise(vec2<f32>(s / 41.0, seed * 5.0 + side)) - 0.5);
        let wander = mix(16.0, 60.0, hash(vec2<f32>(seed * 311.0, side + 3.0)));
        let rough = smoothstep(0.5, 0.85, value_noise(vec2<f32>(s / 57.0 + side * 7.0, seed * 29.0)));
        let edge = across
            + 0.17 * (value_noise(vec2<f32>(s_warped / wander, seed * 9.0 + side * 4.0)) - 0.5)
            + rough * 0.05 * (value_noise(vec2<f32>(s_warped / 8.3, seed * 19.0)) - 0.5);
        cover = 1.0 - smoothstep(0.95 - min(0.12, 3.2 / width), 0.95, edge - 0.05);
        if (cover < 0.004) {
            return paint;
        }
        ridge = gauss((edge - 0.80) / 0.085)
            * (0.12 + 1.5 * pow(value_noise(vec2<f32>(s_warped / 58.0, seed * 41.0 + side * 3.0)), 1.6))
            * mix(1.0, side * 1.5, is_knife);
    }
    // Paint above hides the stroke's colour. A fifth of its relief shows.
    let hidden = paint.shows.x <= 0.0;
    let hair = bristle(x, s, seed);

    // A ragged start, bristle by bristle, with a lip where it began.
    var lip = 0.0;
    if (s < 36.0) {
        let from_start = s - 5.0 - 9.0 * value_noise(vec2<f32>(x / 7.0, seed * 31.0)) - 5.0 * hair.x;
        cover *= smoothstep(0.0, 1.6, from_start);
        lip = gauss((from_start - 5.0) / 5.0) * (1.0 - across * across);
    }

    // Running dry: the paint catches on the tops of the weave, then stops.
    var dry = 0.0;
    let share = s / len + (hair.y - 0.5) * 0.24;
    if (share + 0.21 * load.dryness > 1.0 - load.dryness) {
        dry = smoothstep(
            1.0 - load.dryness,
            1.02,
            share + (value_noise(vec2<f32>(x / 6.0, seed * 13.0)) - 0.5) * 0.42 * load.dryness,
        );
    }
    let rag = min(0.13 * len, 34.0);
    let to_end = len - s - 7.0 * (hair.x - 0.5);
    if (to_end < 12.0 + rag) {
        let end_rag = rag * value_noise(vec2<f32>(x / 3.4 + 5.0, seed * 23.0));
        dry = max(dry, 1.3 * (1.0 - smoothstep(1.0, 12.0, to_end - end_rag)));
    }
    if (dry > 0.001) {
        let wet = hair.x * 0.8 + catches_here * 0.22;
        cover *= smoothstep(dry - 0.10, dry + 0.07, wet + 0.12);
    }
    // The ground keeps inside its ragged margin.
    cover *= smoothstep(-6.0, 10.0, margin_here + 14.0 * (hair.x - 0.5));
    if (cover < 0.004) {
        return paint;
    }

    // Bristle furrows: a knife leaves it smoother.
    let furrows = mix(1.0, 0.34, is_knife);
    let height = load.thickness
        * (0.50 + furrows * 1.35 * (hair.x - 0.5) + 0.62 * ridge + 0.5 * lip) * (1.0 - 0.55 * dry)
        + 0.5 * load.thickness * (1.0 - dry) * (heaves_here - 0.5);
    let covering = cover * mix(0.82, 0.4, dry) * min(1.0, 0.35 + load.thickness * 0.35);

    var color = vec3<f32>(0.0);
    if (!hidden) {
        // The two colours on the brush lie beside each other in streaks.
        let streak = smoothstep(
            0.36,
            0.66,
            value_noise(vec2<f32>(x / 5.2 + seed * 77.0, s / 210.0 + seed)) * 0.6
                + 0.4 * value_noise(vec2<f32>(x / 2.2 - seed * 33.0, s / 120.0)),
        );
        color = mix(palette(load.colors.x), palette(load.colors.y), streak * mix(0.75, 0.5, is_knife));
        color *= 0.93 + 0.16 * hair.x;
    }
    return under(paint, color, cover, max(height, 0.04), covering);
}

// Whether the knife laid a stroke of the ground's body.
fn body_tool(g: vec4<f32>, quiet: bool) -> f32 {
    return select(1.0, KNIFE, g.y < select(0.24, 0.6, quiet));
}

// What the brush carries for a stroke of the coat `kind` round `centre`. `h`
// and `g` are its hashes.
fn stroke_load(kind: i32, centre: vec2<f32>, quiet: bool, h: vec4<f32>, g: vec4<f32>) -> Load {
    switch kind {
        case PRIMER: {
            let colors = vec2<f32>(
                pick(vec4<f32>(8.0, 9.0, 10.0, 9.0), g.z),
                pick(vec4<f32>(8.0, 9.0, 8.0, 9.0), g.w),
            );
            return Load(1.0, colors, mix(0.2, 0.4, h.x), mix(0.45, 0.75, h.y));
        }
        case UNDERPAINTING: {
            let colors = vec2<f32>(
                pick(vec4<f32>(0.0, 1.0, 6.0, 7.0), g.z),
                pick(vec4<f32>(0.0, 2.0, 6.0, 0.0), g.w),
            );
            return Load(1.0, colors, mix(0.3, 0.6, h.x), mix(0.8, 1.2, h.y));
        }
        case SWEEPS: {
            let colors = vec2<f32>(
                pick(vec4<f32>(0.0, 1.0, 0.0, 2.0), g.z),
                pick(vec4<f32>(0.0, 2.0, 6.0, 0.0), g.w),
            );
            return Load(1.0, colors, 0.12, mix(1.0, 1.4, h.y));
        }
        case ACCENTS: {
            let colors = vec2<f32>(
                pick(vec4<f32>(4.0, 3.0, 4.0, 2.0), g.z),
                pick(vec4<f32>(5.0, 4.0, 3.0, 2.0), g.w),
            );
            return Load(step(0.35, g.x), colors, mix(0.4, 0.8, h.x), mix(2.4, 3.8, h.y));
        }
        default: {
            // Lighter toward the lamp's corner, dark behind the type.
            let light = 1.05 - centre.x / stage.x * 0.75 - centre.y / stage.y * 0.75
                + (g.x - 0.5) * 0.7;
            var first = vec4<f32>(0.0, 2.0, 6.0, 1.0);
            var second = vec4<f32>(2.0, 3.0, 6.0, 2.0);
            if (quiet) {
                first = vec4<f32>(0.0, 0.0, 2.0, 1.0);
                second = vec4<f32>(0.0, 2.0, 6.0, 0.0);
            } else if (light > 0.62) {
                first = vec4<f32>(3.0, 3.0, 4.0, 2.0);
                second = vec4<f32>(4.0, 5.0, 3.0, 4.0);
            } else if (light > 0.3) {
                first = vec4<f32>(2.0, 2.0, 3.0, 0.0);
                second = vec4<f32>(3.0, 2.0, 6.0, 4.0);
            }
            return Load(
                body_tool(g, quiet),
                vec2<f32>(pick(first, g.w), pick(second, h.y)),
                mix(0.25, 0.72, h.x),
                select(mix(1.7, 2.9, h.y), mix(1.0, 1.5, h.y), quiet),
            );
        }
    }
}

// The coat at `index` from the top, or one without reach where it has no
// stroke over `p`.
fn coat_at(index: i32, p: vec2<f32>) -> Coat {
    let sweep = body_right + 70.0;
    var coat: Coat;
    coat.bend = 0.0044;
    switch index {
        case 0: {
            // Last accents above the type: shorter, thicker, brighter.
            coat.kind = ACCENTS;
            coat.hashes = 5.0;
            coat.cell = vec2<f32>(190.0, 140.0);
            coat.length = vec2<f32>(150.0, 150.0) * stroke_scale;
            coat.width = vec2<f32>(34.0, 28.0) * max(0.75, stroke_scale);
            coat.turn = 0.6;
            coat.back = 0.5;
            if (p.y - 0.5 * (coat.length.x + coat.length.y) > body_band.x - 120.0) {
                return coat;
            }
        }
        case 1, 2, 3: {
            // The body of the ground: thick and lively away from the type,
            // calm and level behind it.
            coat.kind = BODY;
            coat.hashes = 3.0;
            if (index == 1) {
                coat.hashes = 6.0;
                coat.shift = vec2<f32>(0.25, 0.75);
            } else if (index == 2) {
                coat.hashes = 4.0;
                coat.shift = vec2<f32>(0.5);
            }
            coat.cell = vec2<f32>(150.0, 150.0);
            coat.length = vec2<f32>(190.0, 140.0) * stroke_scale;
            coat.width = vec2<f32>(50.0, 50.0) * max(0.7, stroke_scale);
            coat.turn = 0.56;
            coat.back = 0.42;
        }
        case 4: {
            // Solid dark sweeps under the small type, so it reads.
            coat.kind = SWEEPS;
            coat.hashes = 2.0;
            coat.cell = vec2<f32>(sweep / 3.0, 40.0);
            coat.length = vec2<f32>(0.42, 0.14) * sweep;
            coat.width = vec2<f32>(62.0, 22.0);
            coat.turn = 0.06;
            coat.back = 0.5;
            coat.bend = 0.0;
            if ((p.y <= body_band.x - 70.0) | (p.y >= body_band.y + 70.0) | (p.x >= sweep + 70.0)) {
                return coat;
            }
        }
        case 5, 6: {
            // A lean, dark underpainting.
            coat.kind = UNDERPAINTING;
            coat.hashes = 1.0;
            coat.cell = vec2<f32>(150.0, 150.0);
            coat.shift = vec2<f32>(select(0.0, 0.5, index == 5));
            coat.length = vec2<f32>(200.0, 130.0) * stroke_scale;
            coat.width = vec2<f32>(60.0, 36.0);
            coat.turn = 1.0;
            coat.back = 0.45;
            coat.bend = 0.0044 * 0.55;
        }
        default: {
            // Primer, scrubbed on thin and level.
            coat.kind = PRIMER;
            coat.cell = vec2<f32>(190.0, 62.0);
            coat.length = vec2<f32>(300.0, 170.0) * stroke_scale;
            coat.width = vec2<f32>(70.0, 40.0);
            coat.turn = 0.14;
            coat.back = 0.5;
            coat.bend = 0.0;
        }
    }
    let half_length = 0.5 * (coat.length.x + coat.length.y) + 2.5;
    let half_width = EDGE * (coat.width.x + coat.width.y) + 0.25 * coat.bend * half_length * half_length;
    coat.reach = length(vec2<f32>(half_length, half_width));
    return coat;
}

fn ground(above: Paint, p: vec2<f32>) -> Paint {
    if (hides_all(above)) {
        return above;
    }
    var paint = above;
    let weave = linen(p);
    margin_here = inside_margin(p, 4.0);
    if (margin_here <= -13.0) {
        return canvas(paint, p, weave);
    }
    catches_here = weave.x * (0.15 + 1.1 * value_noise(p / 7.3 + 3.0));
    heaves_here = value_noise(p / 31.0);
    for (var index = 0; index < 8; index++) {
        let coat = coat_at(index, p);
        let base = floor(p / coat.cell - coat.shift);
        let inside = p / coat.cell - coat.shift - base;
        // Within half a cell of its middle: a point sees every stroke that
        // reaches it among the nine cells round its own. They are painted in
        // rows from the top, so every point sees them in the same order.
        var step_to = vec2<f32>(2.0, 1.0);
        for (var k = 0; k < 9; k++) {
            step_to.x -= 1.0;
            if (step_to.x < -1.0) {
                step_to = vec2<f32>(1.0, step_to.y - 1.0);
            }
            let nearest = max(abs(step_to + 0.5 - inside) - 0.25, vec2<f32>(0.0)) * coat.cell;
            if (dot(nearest, nearest) >= coat.reach * coat.reach) {
                continue;
            }
            let at = base + step_to + coat.shift;
            let key = at + coat.hashes * vec2<f32>(101.0, 37.0);
            let first = hash4(key);
            let centre = (at + 0.5 + (first.xy - 0.5) * 0.5) * coat.cell;
            let q = p - centre;
            let quiet = behind_small_type(centre);
            if ((dot(q, q) >= coat.reach * coat.reach)
                | ((coat.kind == ACCENTS) & (quiet | (centre.y > body_band.x - 120.0)))) {
                continue;
            }
            let h = hash4(key + 17.0);
            // Where the stroke goes: its turn, whether it goes the other way.
            var way = h.xw;
            var turn = coat.turn;
            var len = coat.length.x + coat.length.y * h.z;
            var follows = true;
            if (coat.kind == PRIMER) {
                way = h.yx;
                follows = false;
            } else if (coat.kind == SWEEPS) {
                way = h.xy;
                follows = false;
            } else if (quiet & (coat.kind == BODY)) {
                turn = 0.2;
                len = mix(260.0, 330.0, h.z) * stroke_scale;
                follows = false;
            }
            var angle = (way.x - 0.5) * turn + select(0.0, PI, way.y < coat.back);
            if (follows) {
                angle += flow(centre);
            }
            let d = vec2<f32>(cos(angle), sin(angle));
            let along = dot(q, d);
            let aside = dot(q, vec2<f32>(-d.y, d.x));
            let s = along + 0.5 * len;
            let bend = coat.bend * along * along;
            if ((s < 5.0) | (s > len + 2.5)
                | (abs(aside) > EDGE * (coat.width.x + coat.width.y) + 0.25 * bend)) {
                continue;
            }
            let g = hash4(key + 41.0);
            var width = coat.width.x + coat.width.y * g.y;
            if (coat.kind == BODY) {
                width = select(44.0 + 36.0 * g.z, 50.0 + 50.0 * g.z, body_tool(g, quiet) < 0.5)
                    * max(0.7, stroke_scale);
            }
            let x = aside - 0.5 * (g.x - 0.5) * bend;
            if ((abs(x) > EDGE * width) | ((coat.kind == ACCENTS) & (g.x < 0.3))) {
                continue;
            }
            paint = lay(paint, Touch(x, s, width, len, first.z), stroke_load(coat.kind, centre, quiet, h, g));
            if (hides_all(paint)) {
                return paint;
            }
        }
    }
    return canvas(paint, p, weave);
}

// ---- the headline

// The headline around a point.
struct HeadField {
    // How much of the headline lies here, its edge softened a little.
    letter: f32,
    // How deep inside a letter the point lies: highest along the middle of
    // a stem.
    depth: f32,
    // How much of the headline lies near.
    halo: f32,
    // The way a brush follows the letters here.
    direction: vec2<f32>,
}

fn head_field(p: vec2<f32>, here: vec4<f32>, em: f32) -> HeadField {
    let centre = head_ink(here);
    var near = 0.0;
    var halo = 0.0;
    var moments = vec4<f32>(0.0);
    var sums = vec2<f32>(0.0);
    for (var i = 0; i < 12; i++) {
        let a = f32(i) * PI / 6.0 + 0.13;
        let o = vec2<f32>(cos(a), sin(a));
        let ink = head_ink(key_at(p + o * em * 0.2));
        halo += ink;
        moments += ink * vec4<f32>(o.x * o.x, o.y * o.y, o.x * o.y, 0.0);
        sums += ink * o;
    }
    if (halo + centre < 0.001) {
        return HeadField(0.0, 0.0, 0.0, vec2<f32>(0.0, 1.0));
    }
    // A ring halfway in steadies the way the brush follows and tells how
    // deep in a letter the point lies.
    var inner = 0.0;
    var weight = halo;
    for (var i = 0; i < 6; i++) {
        let a = f32(i) * PI / 3.0 + 0.4;
        let o = vec2<f32>(cos(a), sin(a)) * 0.55;
        let ink = head_ink(key_at(p + o * em * 0.2));
        inner += ink;
        moments += ink * vec4<f32>(o.x * o.x, o.y * o.y, o.x * o.y, 0.0);
        sums += ink * o;
    }
    weight = max(weight + inner, 1.0e-3);
    for (var i = 0; i < 4; i++) {
        let a = f32(i) * PI * 0.5 + 0.4;
        near += head_ink(key_at(p + vec2<f32>(cos(a), sin(a)) * em * 0.025));
    }
    let mean = sums / weight;
    let xx = moments.x / weight - mean.x * mean.x;
    let yy = moments.y / weight - mean.y * mean.y;
    let xy = moments.z / weight - mean.x * mean.y;
    let strength = sqrt((xx - yy) * (xx - yy) + 4.0 * xy * xy);
    let angle = 0.5 * atan2(2.0 * xy, xx - yy);
    // The field has no sign: the brush runs down a letter, so the way that
    // points down is taken, and a stroke keeps one way along a stem.
    var direction = normalize(mix(vec2<f32>(0.0, 1.0), vec2<f32>(cos(angle), sin(angle)), smoothstep(0.01, 0.08, strength)));
    direction = select(direction, -direction, direction.y < 0.0);
    let letter = 0.5 * centre + 0.125 * near;
    let depth = (centre + near + inner) / 11.0;
    return HeadField(letter, depth, halo / 12.0, direction);
}

// The dark rim piled against the outside of the headline: strokes that
// follow its outline in bands, darkest next to the letters.
fn rim(paint: Paint, p: vec2<f32>, field: HeadField) -> Paint {
    let d = field.direction;
    let wobble = value_noise(p / 31.0) - 0.5;
    let band = field.halo * 6.0 + wobble * 0.8;
    let hair = bristle(band * 9.0, dot(p, d) * 0.6, 0.37);
    let outside = 1.0 - smoothstep(0.25, 0.45, field.letter);
    let cover = smoothstep(0.02, 0.12, field.halo + 0.06 * wobble + 0.04 * (hair.x - 0.5)) * outside;
    if (cover < 0.004) {
        return paint;
    }
    let next_to_letters = smoothstep(0.18, 0.4, field.halo);
    let echo = smoothstep(0.35, 0.65, fract(band));
    var color = mix(palette(select(0.0, 6.0, wobble > 0.0)), palette(2.0), echo * 0.5 * (1.0 - next_to_letters));
    color = mix(color, palette(select(7.0, 1.0, wobble > 0.1)), next_to_letters);
    color *= 0.92 + 0.16 * hair.x;
    let height = 1.6 + 1.1 * (hair.x - 0.5) + 0.9 * gauss((field.halo - 0.3) / 0.12) + 0.4 * echo;
    return under(paint, color, cover * 0.97, height, cover * 0.85);
}

// The letters themselves: first laid in flat, then strokes over them that
// follow the letters and stop at a slightly different place each. The
// paint stands in a smooth bead, highest along the middle of a stem.
fn letters(above: Paint, p: vec2<f32>, here: vec4<f32>, field: HeadField, em: f32, dark: f32) -> Paint {
    let letter = field.letter;
    if (letter < 0.05) {
        return above;
    }
    let accent = smoothstep(0.1, 0.4, accent_ink(here) / max(head_ink(here), 0.05)) * step(0.05, head_ink(here))
        + smoothstep(0.2, 0.5, accent_ink(key_at(p + vec2<f32>(0.0, em * 0.04)))) * (1.0 - step(0.05, head_ink(here)));
    let dome = smoothstep(0.3, 0.95, field.depth);
    let amount = value_noise(p / 37.0 + 11.0);

    var paint = above;
    let bead = (3.0 + 3.2 * dome + 1.2 * amount) * smoothstep(0.25, 0.55, letter);
    // Strokes along the letters, in two coats.
    let d = field.direction;
    let n = vec2<f32>(-d.y, d.x);
    for (var c = 1; c >= 0; c--) {
        let cell = em * 0.45;
        let shift = vec2<f32>(f32(c) * 0.5, f32(c) * 0.33);
        let base = floor(p / cell - shift);
        for (var j = 1; j >= -1; j--) {
            for (var i = 1; i >= -1; i--) {
                let at = base + vec2<f32>(f32(i), f32(j)) + shift;
                // The stroke is 1.1 em long and 0.2 em wide at most, and lies
                // within half a cell of the middle of its own.
                let nearest = max(abs(p / cell - at - 0.5) - 0.25, vec2<f32>(0.0));
                if (dot(nearest, nearest) > 1.57) {
                    continue;
                }
                let key = at + vec2<f32>(f32(c) * 53.0, 7.0);
                let shape = hash4(key);
                let centre = (at + 0.5 + (shape.xy - 0.5) * 0.5) * cell;
                let width = em * mix(0.13, 0.2, shape.z);
                let len = em * mix(0.6, 1.1, shape.w);
                let q = p - centre;
                let x = dot(q, n);
                let s = dot(q, d) + len * 0.5;
                if ((abs(x) > width * 0.53) | (s < 2.0) | (s > len)) {
                    continue;
                }
                let load = hash4(key + 23.0);
                let seed = load.x;
                let hair = bristle(x * 0.8, s, seed);
                let across = abs(x) / (width * 0.5);
                let edge = across + 0.15 * (value_noise(vec2<f32>(s / 14.0, seed * 9.0)) - 0.5);
                var cover = 1.0 - smoothstep(0.6, 0.98, edge);
                let from_start = s - 2.0 - 5.0 * value_noise(vec2<f32>(x / 4.0, seed * 31.0));
                cover *= smoothstep(0.0, 4.0, from_start);
                let to_end = len - s - 8.0 * hair.x - 4.0 * value_noise(vec2<f32>(x / 2.0, seed * 11.0));
                cover *= smoothstep(0.0, 5.0, to_end);
                let ink_level = max(0.27, 0.30 + 0.2 * (value_noise(vec2<f32>(x / 3.0, seed * 7.0 + s / 60.0)) - 0.5));
                cover *= smoothstep(ink_level - 0.05, ink_level + 0.05, letter);
                if (cover < 0.004) {
                    continue;
                }
                let ridge = gauss((edge - 0.7) / 0.15);
                let tail = gauss((to_end - 4.0) / 4.0);
                var height = bead + 1.3 * (hair.x - 0.5) + 0.7 * ridge * dome + 0.6 * tail;

                let streak = smoothstep(0.45, 0.78, value_noise(vec2<f32>(x / 2.6 + seed * 77.0, s / 80.0)));
                let tint = value_noise(vec2<f32>(x / 2.1 - seed * 33.0, s / 130.0 + 3.0));
                let first = 11.0 + floor(load.y * 2.0);
                let second = select(11.0 + floor(load.z * 4.0), select(12.0, 13.0, load.z < 0.3), c == 1);
                var color = mix(palette(first), palette(second), streak * 0.6);
                // White picks up the wet blue under it near the edge of a
                // letter, on a dirty brush.
                let dirty = step(0.62, hash(vec2<f32>(seed * 377.0, 1.0)));
                let blue = smoothstep(0.60, 0.82, tint + 0.2 * (1.0 - dome))
                    * (0.25 + 0.75 * dirty) * (1.0 - 0.7 * s / len);
                color = mix(color, vec3<f32>(0.42, 0.52, 0.82), blue * 0.6);
                color *= 0.95 + 0.07 * hair.x;
                // The orange word: three cadmiums, a yellow streak, a
                // vermilion one.
                let tube = hash(vec2<f32>(seed * 617.0, 7.0));
                var cadmium = select(select(vec3<f32>(0.95, 0.36, 0.05), vec3<f32>(1.0, 0.58, 0.10), tube < 0.8), vec3<f32>(0.98, 0.47, 0.05), tube < 0.45);
                cadmium = mix(cadmium, vec3<f32>(1.0, 0.74, 0.24), streak * 0.62);
                cadmium = mix(cadmium, vec3<f32>(0.86, 0.22, 0.06), smoothstep(0.62, 0.84, tint) * 0.6);
                color = mix(color, cadmium * (0.93 + 0.10 * hair.x), accent);
                // Selected letters are painted again in dark blues.
                let brushed = value_noise(vec2<f32>(x / 2.3, s / 40.0));
                color = mix(color, mix(vec3<f32>(0.03, 0.035, 0.13), vec3<f32>(0.07, 0.085, 0.27), brushed), dark);
                height = mix(height, 3.2 * dome + 2.0 * brushed + 1.2, dark * 0.7);
                paint = under(paint, color, cover, max(height, 0.1), cover * 0.9);
                if (hides_all(paint)) {
                    return paint;
                }
            }
        }
    }

    // The underlayer: white, or orange in the orange word, or dark.
    let white = mix(vec3<f32>(0.84, 0.87, 0.93), vec3<f32>(0.97, 0.95, 0.88), value_noise(p / 23.0));
    let orange = vec3<f32>(1.0, 0.50, 0.08);
    let laid = mix(mix(white, white * orange, accent), vec3<f32>(0.05, 0.06, 0.20), dark);
    let glyph = smoothstep(0.25, 0.5, letter);
    return under(paint, laid, glyph, bead, glyph * 0.95);
}

// ---- the small type

// A hand does not hold a small brush still.
fn hand_wobble(p: vec2<f32>) -> vec2<f32> {
    let slow = vec2<f32>(value_noise(p / 6.3) - 0.5, value_noise(p / 6.3 + 50.0) - 0.5);
    let quick = vec2<f32>(value_noise(p / 2.2 + 20.0) - 0.5, value_noise(p / 2.2 + 70.0) - 0.5);
    return 0.95 * slow + 0.3 * quick;
}

fn small_type(paint: Paint, p: vec2<f32>) -> Paint {
    // Most points lie further from the type than the hand trembles.
    let far = vec2<f32>(0.4, -0.4);
    if (max(max(body_ink(key_at(p + far.xx)), body_ink(key_at(p + far.xy))),
        max(body_ink(key_at(p + far.yx)), body_ink(key_at(p + far.yy)))) <= 0.0) {
        return paint;
    }
    let shifted = key_at(p + hand_wobble(p) * 0.6);
    let glyph = body_ink(shifted);
    if (glyph < 0.003) {
        return paint;
    }
    let dark = selected(shifted);
    let hair = bristle(p.y * 2.0, p.x, 0.71);
    let loaded = smoothstep(0.15, 0.85, value_noise(p / vec2<f32>(52.0, 25.0) + 3.0));
    let word = value_noise(p / vec2<f32>(19.0, 11.0) + 40.0);
    let thin = smoothstep(0.40, 0.78, hair.x + 0.34 * (0.5 - word) + 0.10 * (0.5 - loaded));
    let white = mix(vec3<f32>(0.93, 0.94, 0.95), vec3<f32>(0.985, 0.975, 0.93), word);
    var color = mix(white, vec3<f32>(0.66, 0.73, 0.93), thin * 0.45) * (0.955 + 0.10 * hair.x);
    let brushed = value_noise(vec2<f32>(p.y / 2.3, p.x / 40.0));
    color = mix(color, mix(vec3<f32>(0.03, 0.035, 0.13), vec3<f32>(0.06, 0.07, 0.24), brushed * brushed), dark);
    let height = glyph * mix(0.25 + 0.75 * loaded + 0.85 * (hair.x - 0.5), 0.35 + 0.7 * brushed, dark);
    return under(paint, color, glyph * mix(1.0, 0.85, thin * (1.0 - dark)), max(height, 0.03), glyph * 0.62);
}

// ---- the selection: a wet orange stroke dragged over the dry paint

fn selection_reach(p: vec2<f32>, line: f32) -> f32 {
    var reach = selected(key_at(p)) * 2.0;
    for (var k = 1; k <= 3; k++) {
        let step_x = f32(k) * 0.22 * line;
        let hit = max(selected(key_at(p - vec2<f32>(step_x, 0.0))), selected(key_at(p + vec2<f32>(step_x, 0.0))));
        reach = max(reach, hit * (2.0 - f32(k) * 0.5));
    }
    let spill = max(selected(key_at(p - vec2<f32>(0.0, 0.16 * line))), selected(key_at(p + vec2<f32>(0.0, 0.16 * line))));
    return max(reach, spill * 1.6);
}

fn wet_stroke(paint: Paint, p: vec2<f32>, line: f32, big: f32) -> Paint {
    let reach = selection_reach(p, line);
    if (reach < 0.001) {
        return paint;
    }
    let row = floor(p.y / (line * 1.1));
    let seed = hash(vec2<f32>(row, 13.0));
    let hair = bristle(p.y * 1.3, p.x, seed);
    // Each row's stroke runs out at its own place.
    let end = 0.75 + 0.6 * value_noise(vec2<f32>(p.y / 9.0 + 5.0, seed * 23.0)) + 0.35 * (hair.x - 0.5)
        + 0.2 * (value_noise(vec2<f32>(p.y / 2.2, seed * 7.0)) - 0.5);
    let edge = value_noise(vec2<f32>(p.x / 41.0, seed * 9.0 + step(0.0, p.y)));
    var cover = smoothstep(end - 0.1, end + 0.1, reach) * smoothstep(0.1, 0.35, hair.x + 0.3 * edge + 0.2);
    let streak = smoothstep(0.36, 0.66, value_noise(vec2<f32>(p.y / 5.2 + seed * 77.0, p.x / 210.0)));
    let first = 15.0 + floor(hash(vec2<f32>(row, 3.0)) * 4.0);
    var color = mix(palette(first), palette(17.0), streak * 0.75) * (0.93 + 0.16 * hair.x);
    let blue = smoothstep(0.70, 0.9, value_noise(vec2<f32>(p.y / 2.9 - 4.7, p.x / 70.0 + seed * 9.0)));
    color = mix(color, vec3<f32>(0.36, 0.10, 0.20), blue * 0.3);
    let thickness = mix(2.6, 4.4, big);
    let height = thickness * (0.5 + 1.35 * (hair.x - 0.5) + 0.62 * gauss((reach - end) / 0.15));
    return under(paint, color, cover, max(height, 0.1), cover * 0.82);
}

// ---- the button: a slab of cadmium laid on with a knife

fn slab(above: Paint, p: vec2<f32>, here: vec4<f32>, look: f32) -> Paint {
    var inside = grey(here) * 2.0;
    for (var k = 1; k <= 2; k++) {
        let x = f32(k) * 11.0;
        let hit = max(grey(key_at(p - vec2<f32>(x, 0.0))), grey(key_at(p + vec2<f32>(x, 0.0))));
        inside = max(inside, hit * (2.0 - f32(k) * 0.6));
    }
    let spill = max(grey(key_at(p - vec2<f32>(0.0, 6.0))), grey(key_at(p + vec2<f32>(0.0, 6.0))));
    inside = max(inside, spill * 1.3);
    if (inside < 0.001) {
        return above;
    }
    let band = floor(p.y / 13.0);
    let seed = hash(vec2<f32>(band, 61.0 + look));
    let hair = bristle(p.y, p.x, seed);
    let end = 0.6 + 0.5 * value_noise(vec2<f32>(p.y / 8.0 + 5.0, seed * 23.0)) + 0.35 * (hair.x - 0.5)
        + 0.15 * (value_noise(vec2<f32>(p.y / 2.2, seed * 7.0)) - 0.5);
    let cover = smoothstep(end - 0.08, end + 0.08, inside);
    let streak = smoothstep(0.36, 0.66, value_noise(vec2<f32>(p.y / 5.2 + seed * 77.0, p.x / 210.0)));
    let hovered = step(0.5, look) * step(look, 1.5);
    let pressed = step(1.5, look);
    var color = mix(palette(select(16.0, 18.0, seed < 0.5)), palette(select(15.0, 17.0, seed > 0.3)), streak * 0.6);
    color = mix(color, mix(palette(17.0), vec3<f32>(1.0, 0.70, 0.22), streak * 0.4), hovered * 0.8);
    color *= (0.93 + 0.14 * hair.x) * (1.0 - 0.1 * pressed);
    let thickness = mix(mix(6.5, 8.5, hovered), 2.2, pressed);
    let furrows = mix(0.34, 1.0, step(0.5, seed));
    let height = thickness * (0.55 + furrows * 1.1 * (hair.x - 0.5) + 0.5 * gauss((inside - end) / 0.12));
    // The label, in dark paint over the slab.
    let label = label_ink(here);
    let brushed = value_noise(p / vec2<f32>(9.0, 1.6));
    let paint = under(above, mix(vec3<f32>(0.03, 0.035, 0.13), vec3<f32>(0.06, 0.07, 0.22), brushed), label, (6.2 + 0.5 * brushed) * 0.8 * mix(1.0, 0.4, pressed), label * 0.8);
    return under(paint, color, cover, height, cover * 0.9);
}

@fragment
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
    let texels = vec2<f32>(textureDimensions(input_texture));
    page_size = select(texels, u[63].xy, u[63].x > 0.0);
    unit = max(get_float(0u), 0.05);
    stage = page_size / unit;
    texels_per_unit = texels.x / page_size.x * unit;
    let head_em = get_float(1u);
    let body_em = get_float(2u);
    let look = get_float(3u);
    head_band = vec2<f32>(get_float(4u), get_float(5u));
    body_band = vec2<f32>(get_float(6u), get_float(7u));
    body_right = get_float(8u);
    stroke_scale = min(1.0, stage.x / 900.0);
    let p = input.uv * stage;
    let here = key_at(p);

    // Only the headline has letters that the brush follows.
    let rows = u[3u];
    let near_head = (input.uv.y > rows.x) & (input.uv.y < rows.y);
    let near_type = (input.uv.y > rows.z) & (input.uv.y < rows.w);
    var field = HeadField(0.0, 0.0, 0.0, vec2<f32>(0.0, 1.0));
    if (near_head) {
        field = head_field(p, here, head_em);
    }
    let head_dark = selected(here) * step(0.05, field.letter);
    let in_head = step(head_band.x - 0.2 * head_em, p.y) * step(p.y, head_band.y + 0.2 * head_em);
    let line = mix(body_em * 1.34, head_em * 0.98, in_head);

    var paint = Paint(vec3<f32>(0.0), 0.0, vec2<f32>(1.0));
    if (near_type) {
        paint = small_type(paint, p);
    }
    paint = letters(paint, p, here, field, head_em, head_dark);
    if (near_head | near_type) {
        paint = wet_stroke(paint, p, line, in_head);
    }
    if (near_type) {
        paint = slab(paint, p, here, look);
    }
    if (field.halo > 0.0) {
        paint = rim(paint, p, field);
    }
    paint = ground(paint, p);

    let dither = (hash(input.uv * texels) - 0.5) / 255.0;
    let thickness = clamp(paint.height / MAX_HEIGHT + dither, 0.0, 1.0);
    return vec4<f32>(clamp(paint.color, vec3<f32>(0.0), vec3<f32>(1.0)), HEIGHT_FLOOR + (1.0 - HEIGHT_FLOOR) * thickness);
}
