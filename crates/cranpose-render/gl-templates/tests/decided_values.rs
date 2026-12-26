//! What a pipeline's constants decide reaches the browser decided: through
//! floats, calls, locals and the returns before it, as naga folds them.

use cranpose_gl_templates::{module_templates, with_decided};
use support::expand;

mod support;

/// Each side holds a number of its own, by which the tests find it.
const SHADER: &str = "
override FLAG_OFF: bool = false;
override MODE: i32 = -1;
override EARLY: bool = false;

@group(0) @binding(0) var<uniform> level: vec4<f32>;

fn fixed_or(value: f32, fixed: f32, is_fixed: bool) -> f32 {
    return select(value, fixed, is_fixed);
}

fn strength(off: bool) -> f32 {
    if off {
        return 0.0;
    }
    return level.x;
}

fn covered(turned: bool) -> f32 {
    if EARLY {
        discard;
    }
    if turned {
        return level.z * 0.9375;
    }
    return 1.0;
}

fn bias() -> f32 {
    return level.z;
}

fn raise(value: ptr<function, f32>) {
    *value = level.w;
}

fn first(color: vec4<f32>) -> vec4<f32> {
    if EARLY {
        return color * 0.03125;
    }
    return color * fract(level.x * 0.09375);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var color = vec4<f32>(0.0);
    let flag = fixed_or(level.x, 0.0, FLAG_OFF);
    if flag > 0.5 {
        color.r = 0.0625;
    }
    if clamp(max(flag, 0.0), 0.0, 1.0) > 0.0 {
        color.r = 0.4375;
    }
    if strength(FLAG_OFF) > 0.0 {
        color.r = 0.71875;
    }
    if u32(MODE) > 5u {
        color.r = 0.65625;
    }
    let mode = select(level.y, f32(MODE), MODE >= 0);
    if mode == 1.0 {
        color.g = 0.125;
    }
    if 1.5 < mode {
        color.g = 0.1875;
    }
    if mode == 2.0 && bias() > 0.25 {
        color.g = 0.3125;
    }

    var looped = 0.0;
    for (var turn = 0u; turn < 4u; turn++) {
        if looped > 0.5 {
            color.b = 0.5625;
        }
        looped = level.w;
    }
    if looped > 0.5 {
        color.b = 0.6875;
    }
    var switched = 0.0;
    switch u32(position.x) {
        case 1u: { switched = level.w; }
        default: {}
    }
    if switched > 0.5 {
        color.b = 0.78125;
    }
    var raised = 0.0;
    raise(&raised);
    if raised > 0.5 {
        color.b = 0.84375;
    }
    return first(color * covered(position.z > 0.5));
}
";

fn holds(constants: &[(&str, f64)], number: &str) -> bool {
    let templates = module_templates(SHADER).expect("generates");
    expand(&templates[0], constants)
        .expect("expands")
        .contains(number)
}

#[test]
fn a_uniform_a_constant_fixes_at_zero_drops_what_it_switches_on() {
    for side in ["0.0625", "0.4375", "0.71875"] {
        assert!(holds(&[("FLAG_OFF", 0.0)], side), "{side}");
        assert!(!holds(&[("FLAG_OFF", 1.0)], side), "{side}");
    }
}

#[test]
fn a_constant_of_one_value_leaves_the_template() {
    let source = with_decided(SHADER, &[("EARLY", "true"), ("MODE", "1i")]);
    let templates = module_templates(&source).expect("generates");
    let macros = &templates[0].generated.macros;
    let named: Vec<&str> = macros.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(named, ["FLAG_OFF"]);
    let glsl = &templates[0].generated.glsl;
    for kept in ["0.03125", "0.125"] {
        assert!(glsl.contains(kept), "{kept}");
    }
    for gone in ["0.09375", "0.1875", "0.3125"] {
        assert!(!glsl.contains(gone), "{gone}");
    }
}

#[test]
fn a_mode_compared_as_a_float_keeps_its_own_sides() {
    let sides = ["0.125", "0.1875", "0.3125"];
    for (mode, kept) in [
        (-1.0, [true, true, true]),
        (0.0, [false, false, false]),
        (1.0, [true, false, false]),
        (2.0, [false, true, true]),
        (3.0, [false, true, false]),
    ] {
        let found = sides.map(|side| holds(&[("MODE", mode)], side));
        assert_eq!(found, kept, "MODE {mode}");
    }
}

#[test]
fn code_after_a_return_the_constants_take_is_gone() {
    assert!(holds(&[("EARLY", 0.0)], "0.09375"));
    assert!(!holds(&[("EARLY", 1.0)], "0.09375"));
    assert!(holds(&[("EARLY", 1.0)], "0.03125"));
}

// A function that ends in a `discard` alone returns nothing, which a browser
// takes for an error.
#[test]
fn code_after_a_discard_stays() {
    assert!(holds(&[("EARLY", 1.0)], "0.9375"));
    assert!(holds(&[("EARLY", 0.0)], "0.9375"));
}

#[test]
fn a_negative_number_made_unsigned_is_left_to_the_run() {
    assert!(holds(&[("MODE", -1.0)], "0.65625"));
    assert!(!holds(&[("MODE", 3.0)], "0.65625"));
}

// naga writes `a && b` as an `if` that stores to a local. The compilers of the
// browsers make better code of the operator.
#[test]
fn an_operator_with_a_side_the_constants_decide_stays_an_operator() {
    let templates = module_templates(SHADER).expect("generates");
    for mode in [-1.0, 2.0] {
        let glsl = expand(&templates[0], &[("MODE", mode)]).expect("expands");
        let line = glsl.lines().find(|line| line.contains("> 0.25"));
        let line = line.expect("the comparison is in the text");
        assert!(line.contains("&&"), "MODE {mode}: {line}");
    }
}

#[test]
fn a_local_a_loop_a_switch_or_a_call_stores_to_is_left_to_the_run() {
    for side in ["0.5625", "0.6875", "0.78125", "0.84375"] {
        assert!(holds(&[("FLAG_OFF", 1.0), ("MODE", 0.0)], side), "{side}");
    }
}
