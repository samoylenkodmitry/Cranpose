//! The estimate of what a fragment shader computes for one pixel.

use cranpose_shader_passes::{AppShader, AppShaderKind, AppShaderTarget};

const ROUND: &str = "value = value * 1.5 + 0.5;";

// The operations of an effect whose fragment stage runs `body` on the
// variable `value`. `u.rounds` is a number that the module does not tell.
fn operations(body: &str) -> u64 {
    let source = format!(
        "struct Told {{ rounds: i32 }}
        @group(1) @binding(0) var<uniform> u: Told;
        const FOUR: i32 = 4;
        fn rewind(count: ptr<function, i32>) {{ *count = u.rounds; }}
        fn grain(at: f32) -> f32 {{ return sin(at) * 3.0; }}
        @vertex
        fn fullscreen_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {{
            return vec4<f32>(f32(index), 0.0, 0.0, 1.0);
        }}
        @fragment
        fn effect_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {{
            var value = at.x;
            {body}
            return vec4<f32>(value);
        }}"
    );
    AppShader::parse(&source, AppShaderKind::Effect, AppShaderTarget::NotGl)
        .unwrap_or_else(|error| panic!("{body}: {error}"))
        .facts
        .operations
}

fn counted(rounds: u32) -> u64 {
    operations(&format!("for (var i = 0; i < {rounds}; i++) {{ {ROUND} }}"))
}

#[test]
fn a_loop_with_a_constant_bound_counts_each_round() {
    let still = operations("");
    let round = counted(1) - still;
    assert!(round >= 2, "a round multiplies and adds: {round}");
    for rounds in [2, 9, 100, 4096] {
        assert_eq!(
            counted(rounds) - still,
            round * u64::from(rounds),
            "{rounds} rounds"
        );
    }
    for loop_of_four in [
        "for (var i = -1; i <= 2; i++) { ROUND }",
        "for (var i = 8; i > 0; i -= 2) { ROUND }",
        "for (var i = 0; FOUR > i; i++) { ROUND }",
        "var i = 7; i = 0; while (i < FOUR) { ROUND i += 1; }",
        "for (var i = 0; i != 4; i++) { ROUND }",
        "loop { ROUND continuing { rounds += 1; break if rounds >= 4; } }",
    ] {
        let body = format!("var rounds = 0; {}", loop_of_four.replace("ROUND", ROUND));
        assert_eq!(operations(&body), counted(4), "{loop_of_four}");
    }
}

#[test]
fn a_loop_counts_as_far_as_the_module_lets_it_run() {
    let four = counted(4);
    for body in [
        "let most = min(u.rounds, 4); for (var i = 0; i < most; i++) { ROUND }",
        "let most = min(FOUR, u.rounds); for (var i = 1; most >= i; i++) { ROUND }",
        "let most = min(9, min(4, u.rounds)); for (var i = 0; i < most; i++) { ROUND }",
        "let most = i32(min(at.x, 4.0)); for (var i = 0; i < most; i++) { ROUND }",
        "let most = clamp(u.rounds, 1, 4); for (var i = 0; i < most; i++) { ROUND }",
        "let least = clamp(u.rounds, 4, 9); for (var i = 8; i > least; i--) { ROUND }",
        "let least = max(u.rounds, 4); for (var i = 8; i > least; i--) { ROUND }",
    ] {
        let count = operations(&body.replace("ROUND", ROUND));
        assert!(
            (four..=four + 16).contains(&count),
            "{body}: {count} for {four}"
        );
    }
}

#[test]
fn loops_multiply_and_calls_count_at_each_round() {
    let still = operations("");
    let nested = operations(&format!(
        "for (var j = 0; j < 3; j++) {{ for (var i = -1; i <= 1; i++) {{ {ROUND} }} }}"
    ));
    let row = counted(3) - still;
    assert!(
        nested - still >= 3 * row,
        "{nested} for three rows of {row}"
    );
    let call = operations("value = grain(value);") - still;
    assert!(call > 1, "a sine and a product: {call}");
    let calls = operations("for (var i = 0; i < 10; i++) { value = grain(value); }");
    assert!(calls - still >= 10 * call, "{calls} for ten times {call}");
}

#[test]
fn a_loop_whose_bound_the_module_does_not_tell_counts_as_32_rounds() {
    let open = counted(32);
    for body in [
        "for (var i = 0; i < u.rounds; i++) { ROUND }",
        "for (var i = u.rounds; i < 4; i++) { ROUND }",
        "let least = max(u.rounds, 4); for (var i = 0; i < least; i++) { ROUND }",
        "let most = min(u.rounds, 4); for (var i = 9; i > most; i--) { ROUND }",
        "for (var i = 0; i < 4; i += u.rounds) { ROUND }",
        "for (var i = 0; i < 4; i++) { ROUND if (at.x > 3.0) { i = 0; } }",
        "for (var i = 0; i < 4; i++) { ROUND rewind(&i); }",
        "var i = 0; if (u.rounds > 2) { i = -9; } while (i < 4) { ROUND i += 1; }",
    ] {
        let count = operations(&body.replace("ROUND", ROUND));
        assert!(
            (open..=open + 32).contains(&count),
            "{body}: {count} for {open}"
        );
    }
}

#[test]
fn the_longer_branch_counts() {
    let long = operations("value = grain(grain(value)) * at.y;");
    for body in [
        "if (at.x > 4.0) { value = grain(grain(value)) * at.y; } else { value = value * 2.0; }",
        "if (at.x > 4.0) { value = value * 2.0; } else { value = grain(grain(value)) * at.y; }",
        "switch (u.rounds) { case 1: { value = grain(grain(value)) * at.y; } default: {} }",
    ] {
        let count = operations(body);
        assert!(
            (long..=long + 1).contains(&count),
            "{body}: {count} for {long}"
        );
    }
}
