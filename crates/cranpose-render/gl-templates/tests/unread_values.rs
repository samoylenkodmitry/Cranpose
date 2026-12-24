//! A value reaches the browser where the constants leave a line that reads it.

use cranpose_gl_templates::module_templates;
use support::expand;

mod support;

// Each value takes a number of its own, by which the tests find it.
const SHADER: &str = "
override RIM_OFF: bool = false;
override LOOP_OFF: bool = false;
override MODE: i32 = -1;

struct Edge {
    width: f32,
    light: vec2<f32>,
}

@group(0) @binding(0) var<uniform> level: vec4<f32>;

fn lit(value: f32) -> f32 {
    return fract(value * 0.0625);
}

fn cut(value: f32) -> f32 {
    if value > 0.1875 {
        discard;
    }
    return value * 0.21875;
}

fn step_of(value: f32) -> f32 {
    let far = value * 0.28125;
    if LOOP_OFF {
        return value;
    }
    return far * far;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var color = position * 0.5;
    let rim = lit(level.x * 0.4375);
    var edge = Edge(level.y * 0.5625, vec2<f32>(0.0));
    if level.z > 0.71875 {
        edge.light = vec2<f32>(rim, level.w * 0.78125);
    }
    let kept = cut(level.y);
    var sum = level.w * 0.84375;
    for (var index = 0; index < 4; index++) {
        sum = sum * 0.90625 + step_of(level.x);
    }
    if !RIM_OFF {
        color.r = color.r + rim * edge.width + edge.light.x + edge.light.y + kept;
    }
    if !LOOP_OFF {
        color.g = color.g + sum;
    }
    if MODE == 1 {
        color.b = color.b + rim;
    }
    return color;
}
";

fn expanded(constants: &[(&str, f64)]) -> String {
    let templates = module_templates(SHADER).unwrap_or_else(|error| panic!("{error}"));
    let fragment = templates
        .iter()
        .find(|template| template.entry_point == "fs_main")
        .expect("the fragment stage");
    expand(fragment, constants).unwrap_or_else(|error| panic!("{error}"))
}

fn holds(constants: &[(&str, f64)], numbers: &[&str]) -> Vec<bool> {
    let glsl = expanded(constants);
    numbers.iter().map(|number| glsl.contains(number)).collect()
}

#[test]
fn a_value_goes_with_its_last_reader() {
    // A value, the call that makes it, a struct's field and a store in a
    // branch of the run, with the branch.
    let rim = ["0.4375", "0.0625", "0.5625", "0.78125", "0.71875"];
    assert_eq!(holds(&[], &rim), [true; 5]);
    assert_eq!(holds(&[("RIM_OFF", 1.0)], &rim), [false; 5]);
}

#[test]
fn a_value_stays_for_the_one_reader_left() {
    let rim = ["0.4375", "0.0625", "0.5625", "0.78125"];
    let constants = [("RIM_OFF", 1.0), ("MODE", 1.0)];
    assert_eq!(holds(&constants, &rim), [true, true, false, false]);
}

#[test]
fn a_value_that_only_its_own_loop_reads_goes() {
    let sum = ["0.84375", "0.90625", "0.28125"];
    assert_eq!(holds(&[], &sum), [true; 3]);
    assert_eq!(holds(&[("LOOP_OFF", 1.0)], &sum), [false; 3]);
}

#[test]
fn a_call_that_can_end_the_fragment_stays() {
    let cut = ["discard;", "0.1875"];
    assert_eq!(holds(&[("RIM_OFF", 1.0)], &cut), [true; 2]);
}
