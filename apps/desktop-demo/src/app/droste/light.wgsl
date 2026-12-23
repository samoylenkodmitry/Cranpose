// The light of a copy's hour, for the wall and for what hangs on it. How
// far around the wall's focus a point lies, which its normal carries, moves
// the light on by the winding.
//
// params: 0..2 = the shade's colour in the middle of a walk around; 3 = how
// much the lamp burns there; 4..6 = the sun's colour there; 7 = the wind,
// zero for a wall whose hour is the same all around; 8..11 and 12..14 = how
// the same change along the walk; 16..19 and 20..22 = how that change bends;
// 24, 25 = where a ripple started on the wall; 26 = how far it reaches;
// 27 = how strong it is; 28 = the wall's height for a width of one; 29 =
// the lamp's place down the wall.

const STEP_LOG2: f32 = 1.1375035;
// The steps at which a copy is too small to show more than its glow.
const SMALLEST: f32 = 5.0;
const FAR_GLOW: vec3<f32> = vec3<f32>(1.0, 0.94, 0.80);

// How many steps smaller than its painting a wall shows whose pixels take
// `texels` of it across.
fn steps_smaller(texels: f32) -> f32 {
    return clamp(log2(max(texels, 1.0e-3)) / STEP_LOG2 - 0.18, 0.0, SMALLEST);
}

// The sun through a window of six panes, thrown across the wall.
fn sunlit(p: vec2<f32>) -> f32 {
    let across = p.x - p.y * 0.62;
    let down = p.y + p.x * 0.16;
    let soft = 0.018 + 0.05 * p.y;
    let left = smoothstep(-0.02 - soft, -0.02 + soft, across)
        - smoothstep(0.235 - soft, 0.235 + soft, across);
    let right = smoothstep(0.275 - soft, 0.275 + soft, across)
        - smoothstep(0.56 - soft, 0.56 + soft, across);
    let bars = smoothstep(0.012, 0.012 + soft, abs(down - 0.34))
        * smoothstep(0.012, 0.012 + soft, abs(down - 0.62));
    return (left + right) * bars;
}

// The colour of `paint` at the point `uv` of the wall, on a copy that shows
// `size` steps smaller than its painting.
fn in_light(paint: vec3<f32>, uv: vec2<f32>, normal: vec3<f32>, size: f32) -> vec3<f32> {
    var shadow = vec4<f32>(shaded_param(0u), shaded_param(1u), shaded_param(2u), shaded_param(3u));
    var sun = vec3<f32>(shaded_param(4u), shaded_param(5u), shaded_param(6u));
    if (shaded_param(7u) > 0.0) {
        let walk = -normal.x / normal.z;
        let bend = 2.0 * walk * walk;
        shadow += walk * vec4<f32>(shaded_param(8u), shaded_param(9u), shaded_param(10u), shaded_param(11u))
            + bend * vec4<f32>(shaded_param(16u), shaded_param(17u), shaded_param(18u), shaded_param(19u));
        sun += walk * vec3<f32>(shaded_param(12u), shaded_param(13u), shaded_param(14u))
            + bend * vec3<f32>(shaded_param(20u), shaded_param(21u), shaded_param(22u));
    }

    let height = shaded_param(28u);
    let p = vec2<f32>(uv.x, uv.y * height);
    var light = shadow.rgb + sun * sunlit(p);
    if (shadow.w > 0.004) {
        // The lamp on the frame throws its light up the wall and down over
        // the picture.
        let from_lamp = p - vec2<f32>(0.5, shaded_param(29u) * height);
        let reach = length(from_lamp * vec2<f32>(0.62, 1.0));
        let pool = 1.0 / (1.0 + 34.0 * reach * reach);
        light += shadow.w * pool * vec3<f32>(1.55, 1.10, 0.62);
    }
    var lit = paint * light;
    if (shaded_param(27u) > 0.0) {
        let from_tap = (uv - vec2<f32>(shaded_param(24u), shaded_param(25u))) * vec2<f32>(1.0, height);
        // A bright crest with a glow that trails it.
        let away = (shaded_param(26u) - length(from_tap)) * 34.0;
        let crest = exp(-away * away) + 0.34 * exp(-0.5 * away) * step(0.0, away);
        lit = mix(
            lit,
            vec3<f32>(1.0, 0.79, 0.36) * (0.42 + 0.72 * paint),
            0.80 * min(crest, 1.0) * shaded_param(27u),
        );
    }
    lit = mix(lit, FAR_GLOW, smoothstep(SMALLEST - 0.8, SMALLEST, size) * 0.8);
    return min(lit, vec3<f32>(1.0));
}
