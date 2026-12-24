//! The temporaries the GLSL writer moves into their readers, and those it
//! keeps where they stand.

use cranpose_gl_templates::module_templates;

// The body of `shade` in the template of a fragment shader that calls it.
fn shade(body: &str) -> String {
    let source = format!(
        "
override HALVED: bool = false;
var<private> calls: f32 = 0.0;
@group(0) @binding(0) var<uniform> level: vec4<f32>;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var linear: sampler;

fn curve(value: f32) -> f32 {{ return value * value + level.w; }}
fn counted(value: f32) -> f32 {{ calls = calls + 1.0; return value + calls; }}

fn shade(a: f32, b: f32) -> f32 {{ {body} }}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {{
    return vec4<f32>(shade(position.x, position.y));
}}"
    );
    let templates = module_templates(&source).unwrap_or_else(|error| panic!("{error}"));
    let glsl = &templates[0].generated.glsl;
    let (_, from) = glsl.split_once("float shade(").expect("shade is written");
    let (body, _) = from.split_once("\n}").expect("shade ends");
    body.to_string()
}

fn position(body: &str, text: &str) -> usize {
    body.find(text)
        .unwrap_or_else(|| panic!("no {text} in\n{body}"))
}

#[test]
fn a_value_read_once_stands_in_its_reader() {
    let body = shade("let scaled = a * level.x; let bent = curve(scaled); return bent + b;");
    assert_eq!(body.lines().count(), 2, "one statement:\n{body}");
    assert_eq!(body.matches("curve(").count(), 1, "{body}");
}

#[test]
fn a_value_read_twice_is_worked_out_once() {
    let body = shade("let bent = curve(a); return bent * bent;");
    assert_eq!(body.matches("curve(").count(), 1, "{body}");
}

#[test]
fn a_value_loaded_before_a_store_keeps_the_old_value() {
    let body = shade("var sum = a; let before = sum; sum = b; return before - sum;");
    assert!(
        position(&body, "= sum;") < position(&body, "sum = b"),
        "the load comes first:\n{body}"
    );
}

#[test]
fn a_value_a_branch_or_a_loop_reads_is_worked_out_before_it() {
    for (head, body) in [
        (
            "if (",
            "let bent = curve(a); if (b > 0.0) { return bent; } return b;",
        ),
        (
            "while(",
            "let bent = curve(a); var sum = b;
             loop { sum = sum + bent; if (sum > 9.0) { break; } }
             return sum;",
        ),
    ] {
        let body = shade(body);
        assert!(
            position(&body, "curve(") < position(&body, head),
            "{head} stands after the call:\n{body}"
        );
    }
}

#[test]
fn a_call_stays_before_a_later_call_and_one_that_writes_stays_a_statement() {
    let body = shade("let first = curve(a); let second = counted(b); return first + second;");
    let result = position(&body, "return");
    assert!(position(&body, "curve(") < position(&body, "counted("));
    assert!(position(&body, "counted(") < result, "{body}");
}

#[test]
fn a_call_stays_out_of_the_side_an_operator_may_skip() {
    for body in [
        "let high = b > 0.0; let bent = curve(a); return select(b, bent, high);",
        "let high = b > 0.0; let bent = curve(a); return select(a, b, high & (bent > 0.0));",
    ] {
        let body = shade(body);
        assert!(
            position(&body, "curve(") < position(&body, "return"),
            "the call runs in any case:\n{body}"
        );
    }
}

#[test]
fn an_operand_the_text_repeats_is_worked_out_once() {
    let body = shade("return curve(a) % b;");
    assert_eq!(body.matches("curve(").count(), 1, "{body}");
}

#[test]
fn no_value_crosses_a_line_of_the_preprocessor() {
    let body = shade("let bent = curve(a); if (HALVED) { return bent * 0.5; } return bent;");
    assert!(
        position(&body, "curve(") < position(&body, "#if"),
        "the call stands outside the constant's code:\n{body}"
    );
}

#[test]
fn a_texture_sample_and_a_derivative_stay_temporaries() {
    for (body, work) in [
        (
            "let color = textureSample(image, linear, vec2<f32>(a, b)); return color.x * b;",
            "texture(",
        ),
        ("let slope = fwidth(a); return slope * b;", "fwidth("),
    ] {
        let body = shade(body);
        assert!(position(&body, work) < position(&body, "return"), "{body}");
    }
}

#[test]
fn work_keeps_its_place_before_and_after_a_call_and_a_branch() {
    for (body, first, second) in [
        (
            "let bent = curve(a); let product = a * b; return product - bent;",
            "curve(",
            "(a * b)",
        ),
        (
            "let product = a * b; let side = select(a, b, b > 0.0); return product - side;",
            "(a * b)",
            "?",
        ),
        (
            "let product = a * b; return select(a, b, b > 0.0) - product;",
            "(a * b)",
            "?",
        ),
    ] {
        let body = shade(body);
        assert!(
            position(&body, first) < position(&body, second),
            "{first} comes before {second}:\n{body}"
        );
    }
}

#[test]
fn an_operator_a_local_holds_stays_out_of_a_larger_expression() {
    let body = shade(
        "let near = (a > 0.0 && curve(b) > 0.0) || curve(a) > 1.0; if (near) { return a; } return b;",
    );
    assert!(body.contains("bool local = ((a > 0.0) && "), "{body}");
    assert_eq!(body.matches("bool ").count(), 1, "{body}");
}

// How deep the parentheses of `text` nest.
fn depth(text: &str) -> i32 {
    let mut open = 0;
    let mut deepest = 0;
    for byte in text.bytes() {
        open += i32::from(byte == b'(') - i32::from(byte == b')');
        deepest = deepest.max(open);
    }
    deepest
}

#[test]
fn long_chains_stay_within_the_nesting_a_browser_takes() {
    for link in ["curve(#)", "# * b + 1.0"] {
        let steps: String = (1..600)
            .map(|step| {
                let value = link.replace('#', &format!("v{}", step - 1));
                format!("let v{step} = {value}; ")
            })
            .collect();
        let body = shade(&format!("let v0 = a; {steps} return v599;"));
        assert!(depth(&body) < 256, "{link} nests {} deep", depth(&body));
    }
}

#[test]
fn a_call_stands_in_the_side_that_a_constant_picks() {
    let body = shade("let bent = curve(a); return select(bent, 0.5, HALVED) * b;");
    assert!(body.contains("? 0.5 : curve(a))"), "{body}");
    let body = shade("let bent = curve(a); return select(0.5, bent, HALVED) * b;");
    assert!(body.contains("? curve(a) : 0.5)"), "{body}");
}

#[test]
fn a_call_that_a_later_line_can_change_stays_before_it() {
    let body = shade(
        "let bent = curve(a); let next = counted(b);
         return select(bent, 0.5, HALVED) + next;",
    );
    assert!(
        position(&body, "curve(") < position(&body, "counted("),
        "{body}"
    );
    let body = shade(
        "let bent = curve(a); var sum = b;
         loop { sum = sum + select(bent, 0.5, HALVED); if (sum > 9.0) { break; } }
         return sum;",
    );
    assert!(
        position(&body, "curve(") < position(&body, "while("),
        "{body}"
    );
}
