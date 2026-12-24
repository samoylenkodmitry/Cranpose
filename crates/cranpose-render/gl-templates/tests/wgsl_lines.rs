//! A WebGPU browser takes the code that a pipeline's constants leave, and no
//! more.

use cranpose_gl_templates::wgsl_with_lines;
use cranpose_ui_graphics::{LIQUID_GLASS_WGSL, RUNTIME_SHADER_PRELUDE_WGSL};
use wgpu_hal::kept_wgsl;

const PRELUDE: &str = "
@group(0) @binding(0) var<uniform> level: vec4<f32>;

fn shared_by_all() -> f32 {
    return level.x * 0.0625;
}
";

// Each value takes a number of its own, by which the tests find it.
const SHADER: &str = "
override RIM_OFF: bool = false;
override MODE: i32 = -1;

var<private> sum: f32;

fn rim(value: f32) -> f32 {
    return value * 0.1875;
}

fn far(value: f32) -> f32 {
    return value * 0.21875;
}

fn note(value: f32) {
    if value > 0.5 {
        sum += 0.28125;
    } else if MODE == 1 {
        return;
    } else if MODE == 3 {
        sum += 0.59375;
    }
    sum += 0.34375;
}

fn length_of(value: f32) -> f32 {
    if MODE == 2 {
        return 0.40625;
    }
    return far(value);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    note(level.y);
    if !RIM_OFF & (level.z > 0.0) {
        sum += rim(position.x);
    } else {
        sum += 0.46875;
    }
    for (var index = 0; index < 4; index++) {
        if RIM_OFF { continue; }
        sum += 0.53125;
    }
    return vec4<f32>(sum, length_of(position.y), 0.0, 1.0);
}
";

fn check(text: &str) {
    let module = naga::front::wgsl::parse_str(text)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(text)));
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    if let Err(error) = validator.validate(&module) {
        panic!("{}", error.emit_to_string(text));
    }
}

fn kept(constants: &[(&str, f64)]) -> String {
    let marked = wgsl_with_lines(PRELUDE, &[SHADER]).expect("the shader takes lines");
    let whole = format!("{PRELUDE}{}", marked.concat());
    check(&whole);
    let kept = kept_wgsl(&whole, constants).expect("the lines read whole constants");
    check(&kept);
    kept
}

#[track_caller]
fn assert_holds(text: &str, held: &[&str], gone: &[&str]) {
    for value in held {
        assert!(text.contains(value), "{value} is gone from\n{text}");
    }
    for value in gone {
        assert!(!text.contains(value), "{value} is still in\n{text}");
    }
}

#[test]
fn a_constant_takes_out_the_code_that_it_rules_out() {
    let all = [
        "0.1875", "0.21875", "0.28125", "0.34375", "0.46875", "0.53125",
    ];
    assert_holds(&kept(&[]), &all, &["0.40625"]);
    assert_holds(
        &kept(&[("RIM_OFF", 1.0)]),
        &["0.21875", "0.28125", "0.34375", "0.46875"],
        &["0.1875", "0.53125", "fn rim"],
    );
    assert_holds(&kept(&[("MODE", 2.0)]), &["0.40625"], &["0.21875"]);
}

#[test]
fn a_side_that_returns_leaves_the_code_after_the_other_sides() {
    let returns = kept(&[("MODE", 1.0)]);
    assert_holds(&returns, &["0.28125", "0.34375", "return;"], &[]);
}

/// The code after a chain runs whatever the constants leave of the chain.
#[test]
fn an_else_goes_with_the_test_behind_it() {
    let both = ["0.28125", "0.34375"];
    assert_holds(&kept(&[]), &both, &["0.59375"]);
    assert_holds(&kept(&[("MODE", 3.0)]), &both, &[]);
    assert_holds(&kept(&[("MODE", 3.0)]), &["0.59375"], &["return;"]);
}

#[test]
fn the_prelude_takes_no_lines() {
    let kept = kept(&[]);
    assert!(kept.contains("shared_by_all"), "it is gone from\n{kept}");
}

#[test]
fn the_glass_stays_valid_whatever_its_constants_are() {
    let glass = LIQUID_GLASS_WGSL
        .strip_prefix(RUNTIME_SHADER_PRELUDE_WGSL)
        .expect("the prelude starts the glass");
    let marked = wgsl_with_lines(RUNTIME_SHADER_PRELUDE_WGSL, &[glass]).expect("lines");
    let whole = format!("{RUNTIME_SHADER_PRELUDE_WGSL}{}", marked.concat());
    let switches: Vec<&str> = LIQUID_GLASS_WGSL
        .lines()
        .filter_map(|line| line.strip_prefix("override ")?.split_once(": bool"))
        .map(|(name, _)| name)
        .collect();
    for alone in &switches {
        for (switch, others) in [(1.0, 0.0), (0.0, 1.0)] {
            let mut constants: Vec<(&str, f64)> = Vec::new();
            for name in &switches {
                constants.push((*name, if name == alone { switch } else { others }));
            }
            let kept = kept_wgsl(&whole, &constants).expect("whole constants");
            check(&kept);
            assert!(kept.len() < whole.len());
        }
    }
}
