//! The short names that a release build of a page gives its shaders.

use std::collections::BTreeMap;

use cranpose_gl_templates::{
    BlockBinding, ShortNames, Template, check_wgsl, module_templates, rust_source,
};
use cranpose_ui_graphics::framework_shaders::{MODULES, RUNTIME_MODULES};

fn framework_templates() -> Vec<(&'static str, Vec<Template>)> {
    MODULES
        .into_iter()
        .chain(RUNTIME_MODULES)
        .map(|(name, wgsl)| (name, module_templates(wgsl).expect("generates")))
        .collect()
}

fn templates<'m>(modules: &'m [(&str, Vec<Template>)]) -> impl Iterator<Item = &'m Template> {
    modules.iter().flat_map(|(_, templates)| templates)
}

// The words of `text`, and what stands between them.
fn split(text: &str) -> impl Iterator<Item = &str> {
    let word = |at: char| at.is_ascii_alphanumeric() || at == '_';
    let mut rest = text;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let end = rest
            .find(|at| word(at) != word(first))
            .unwrap_or(rest.len());
        let (part, after) = rest.split_at(end);
        rest = after;
        Some(part)
    })
}

#[test]
fn the_table_of_names_gives_each_text_back() {
    let modules = framework_templates();
    let names = ShortNames::of_glsl(&modules);
    let table = names.table();
    let long: BTreeMap<&str, &str> = table
        .lines()
        .map(|line| line.split_once(' ').expect("a short and a long name"))
        .collect();
    let (mut written, mut short) = (0, 0);
    for template in templates(&modules) {
        let glsl = &template.generated.glsl;
        let shortened = names.shorten(glsl);
        let restored: String = split(&shortened)
            .map(|part| long.get(part).copied().unwrap_or(part))
            .collect();
        assert_eq!(&restored, glsl, "{}", template.entry_point);
        written += glsl.len();
        short += shortened.len();
    }
    assert!(
        short * 10 < written * 8,
        "the names take {short} of {written} bytes"
    );
}

#[test]
fn what_others_look_up_keeps_its_name() {
    let modules = framework_templates();
    let names = ShortNames::of_glsl(&modules);
    let count = |text: &str, name: &str| split(text).filter(|part| *part == name).count();
    let mut instances = 0;
    let mut linked = 0;
    for template in templates(&modules) {
        let glsl = &template.generated.glsl;
        let shortened = names.shorten(glsl);
        let macros = template.generated.macros.iter();
        let kept = macros
            .map(|(constant, _)| format!("CP_{constant}"))
            .chain([naga::back::glsl::FIRST_INSTANCE_BINDING.to_string()])
            .chain((0..16).map(|location| format!("_vs2fs_location{location}")));
        for name in kept {
            let uses = count(glsl, &name);
            assert_eq!(count(&shortened, &name), uses, "{name}");
            instances += usize::from(name == naga::back::glsl::FIRST_INSTANCE_BINDING) * uses;
            linked += usize::from(name.starts_with("_vs2fs")) * uses;
        }
    }
    assert!(instances > 0, "no template reads the first instance");
    assert!(linked > 0, "no stage hands a value to the next");
}

#[test]
fn a_resource_that_the_text_does_not_name_fails_the_build() {
    let mut modules = framework_templates();
    let names = ShortNames::of_glsl(&modules);
    assert!(rust_source(&modules, &names).is_ok());
    let template = &mut modules[0].1[0];
    template.generated.blocks.push(BlockBinding {
        name: "Forgotten_block_0Vertex".to_string(),
        storage: false,
        binding: naga::ResourceBinding {
            group: 0,
            binding: 9,
        },
    });
    let error = rust_source(&modules, &names).expect_err("the text has no such block");
    assert!(error.contains("Forgotten_block_0Vertex"), "{error}");
}

const SHARED: &str = "
struct Seen {
    @builtin(position) position: vec4<f32>,
    @location(0) shade: vec4<f32>,
}
";

const SHADER: &str = "
override SHADES: u32 = 2u;
const PER_GROUP: u32 = 16u;
@group(0) @binding(0) var<uniform> palette: array<vec4<f32>, 4>;
fn shade_of(place: u32) -> vec4<f32> {
    return palette[min(place, SHADES)];
}
@vertex
fn corner(@builtin(vertex_index) vertex_index: u32) -> Seen {
    var seen: Seen;
    let distance_across = f32(vertex_index);
    seen.position = vec4<f32>(distance_across, distance(1.0, 0.0), 0.0, 1.0);
    seen.shade = shade_of(vertex_index);
    return seen;
}
@fragment
fn shaded(seen: Seen) -> @location(0) vec4<f32> {
    return seen.shade.rgba;
}
@compute @workgroup_size(PER_GROUP)
fn sorted(@builtin(global_invocation_id) group: vec3<u32>) {
}
";

#[test]
fn a_shader_keeps_what_its_pipeline_and_the_other_texts_name() {
    let names = ShortNames::of_wgsl([SHADER], [SHARED]);
    let short = names.shorten(SHADER);
    for kept in [
        "override SHADES: u32",
        "fn corner(@builtin(vertex_index) ",
        "fn shaded(",
        "fn sorted(@builtin(global_invocation_id) ",
        "-> Seen {",
        ".position = vec4<f32>(",
        "distance(1.0, 0.0)",
        ".shade.rgba;",
    ] {
        assert!(short.contains(kept), "no `{kept}` in {short}");
    }
    for gone in [
        "palette",
        "shade_of",
        "place",
        "distance_across",
        "PER_GROUP",
    ] {
        assert!(SHADER.contains(gone) && !split(&short).any(|part| part == gone));
    }
    check_wgsl(&[SHARED, &short].concat()).expect("the short names are still a module");
    let missed = short.replacen("fn ", "fn other_", 1);
    let error = check_wgsl(&[SHARED, &missed].concat()).expect_err("a name has no owner");
    assert!(error.contains("no definition in scope"), "{error}");
}
