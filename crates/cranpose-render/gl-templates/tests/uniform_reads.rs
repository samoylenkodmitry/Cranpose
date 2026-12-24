//! A read of a uniform at a constant place reaches the browser as one, without
//! the function that finds the place.

use cranpose_gl_templates::module_templates;

// The body of the entry point of a fragment shader that reads `slots` through
// functions, and the text ahead of it.
fn fragment(color: &str) -> (String, String) {
    let source = format!(
        "
struct Uniforms {{ slots: array<vec4<f32>, 8> }}
@group(0) @binding(0) var<uniform> uniforms: Uniforms;
var<private> turns: f32 = 0.0;

fn get_float(index: u32) -> f32 {{
    return uniforms.slots[index / 4u][index % 4u];
}}
fn get_vec2(index: u32) -> vec2<f32> {{
    return vec2<f32>(get_float(index), get_float(index + 1u));
}}
fn get_vec4(index: u32) -> vec4<f32> {{
    return vec4<f32>(
        get_float(index), get_float(index + 1u), get_float(index + 2u), get_float(index + 3u)
    );
}}
fn extent() -> vec2<f32> {{
    return get_vec2(30u);
}}
fn after(index: u32) -> f32 {{
    let at = index + 1u;
    return uniforms.slots[at / 4u][at % 4u];
}}
fn turned(index: u32) -> f32 {{
    return turns * uniforms.slots[index].x;
}}
fn turn(by: f32) {{ turns = turns + by; }}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {{
    {color}
}}"
    );
    let templates = module_templates(&source).unwrap_or_else(|error| panic!("{error}"));
    let (ahead, body) = templates[0]
        .generated
        .glsl
        .split_once("void main()")
        .expect("the entry point is written");
    (ahead.to_string(), body.to_string())
}

#[test]
fn a_read_of_a_constant_slot_names_its_vector_and_its_component() {
    let (ahead, body) = fragment("return vec4<f32>(get_float(13u), get_vec2(21u), position.x);");
    assert!(body.contains("slots[3].y"), "{body}");
    assert!(body.contains("slots[5].yz"), "{body}");
    assert!(!ahead.contains("get_float("), "nothing calls it:\n{ahead}");
}

#[test]
fn a_read_of_a_whole_vector_names_no_component() {
    let (_, body) = fragment("return get_vec4(12u);");
    assert!(body.contains("slots[3];"), "{body}");
}

#[test]
fn a_function_without_arguments_that_reads_a_slot_is_written_out_too() {
    let (ahead, body) = fragment("return vec4<f32>(extent(), 0.0, 1.0);");
    assert!(body.contains("slots[7].zw"), "{body}");
    assert!(!ahead.contains("slots[7]"), "{ahead}");
}

#[test]
fn a_place_worked_out_ahead_of_the_read_keeps_its_brackets() {
    let (_, body) = fragment("return vec4<f32>(after(6u), after(2u + 1u), 0.0, 1.0);");
    assert!(body.contains("slots[1].w"), "{body}");
    assert!(body.contains("slots[1].x"), "{body}");
}

#[test]
fn a_pair_in_two_vectors_stays_two_reads() {
    let (_, body) = fragment("return vec4<f32>(get_vec2(7u), 0.0, 1.0);");
    assert!(body.contains("slots[1].w"), "{body}");
    assert!(body.contains("slots[2].x"), "{body}");
}

#[test]
fn a_read_of_a_slot_that_the_run_picks_keeps_its_function() {
    let (ahead, body) =
        fragment("return vec4<f32>(get_float(u32(position.x)), get_float(2u), 0.0, 1.0);");
    assert!(body.contains("get_float("), "{body}");
    assert!(body.contains("slots[0].z"), "{body}");
    assert!(ahead.contains("get_float("), "{ahead}");
}

#[test]
fn a_value_that_the_run_changes_keeps_its_function() {
    let (_, body) = fragment(
        "let before = turned(1u); turn(position.x); return vec4<f32>(before, turned(1u), 0.0, 1.0);",
    );
    assert_eq!(body.matches("turned(").count(), 2, "{body}");
}

#[test]
fn a_place_outside_the_array_keeps_its_function() {
    let (_, body) = fragment("return vec4<f32>(get_float(32u), 0.0, 0.0, 1.0);");
    assert!(body.contains("get_float("), "{body}");
}
