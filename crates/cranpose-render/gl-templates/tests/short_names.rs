//! The short names that a release build of a page gives its shaders.

use std::collections::{BTreeMap, BTreeSet};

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

fn is_word(part: &str) -> bool {
    part.starts_with(|at: char| at.is_ascii_alphanumeric() || at == '_')
}

// One long name for each short one, and one short name for each long one.
#[derive(Default)]
struct Pairs<'t>(BTreeMap<&'t str, &'t str>, BTreeMap<&'t str, &'t str>);

impl<'t> Pairs<'t> {
    fn agree(&mut self, long: &'t str, short: &'t str) -> bool {
        *self.0.entry(short).or_insert(long) == long
            && *self.1.entry(long).or_insert(short) == short
    }
}

// Whether each line of the GLSL lies in a function: the writer indents what
// does.
fn in_function(line: &str, inside: &mut bool) -> bool {
    let opens = line.ends_with(") {") && !line.starts_with([' ', '#']);
    let now = *inside || opens;
    *inside = now && !line.starts_with('}');
    now
}

// Fails unless the GLSL `short` is `long` with one name for each name: one of
// the page outside of the functions and where a function takes it from there,
// and one of its own for each variable of a function. Returns how many words
// are now `a`.
fn check_same_code(long: &str, short: &str) -> usize {
    let lines = short.lines().count();
    assert_eq!(long.lines().count(), lines, "the names moved a line");
    let (mut page, mut members) = (Pairs::default(), Pairs::default());
    let mut function = Pairs::default();
    let mut inside = false;
    let mut first_names = 0;
    for (long, short) in long.lines().zip(short.lines()) {
        let was_inside = inside;
        let here = in_function(long, &mut inside);
        if here && !was_inside {
            function = Pairs::default();
        }
        let of_type = !here && long.starts_with(' ');
        assert_eq!(split(long).count(), split(short).count(), "{long}");
        let mut before = "";
        for (long_part, short_part) in split(long).zip(split(short)) {
            let member = before.ends_with('.');
            before = long_part;
            let agree = if !is_word(long_part) {
                long_part == short_part
            } else if member || of_type {
                members.agree(long_part, short_part)
            } else if here {
                first_names += usize::from(short_part == "a" && long_part != "a");
                let known = page.1.get(long_part);
                known.is_none_or(|known| *known == short_part)
                    && function.agree(long_part, short_part)
            } else {
                page.agree(long_part, short_part)
            };
            assert!(agree, "`{long}` became `{short}`");
        }
    }
    first_names
}

#[test]
fn each_function_reads_as_it_did_and_counts_its_names_from_a() {
    let modules = framework_templates();
    let names = ShortNames::of_glsl(&modules);
    let (mut written, mut short, mut first_names) = (0, 0, 0);
    for template in templates(&modules) {
        let glsl = &template.generated.glsl;
        let shortened = names.shorten(glsl);
        first_names += check_same_code(glsl, &shortened);
        written += glsl.len();
        short += shortened.len();
    }
    assert!(first_names > 0, "no function counts from `a`");
    assert!(
        short * 10 < written * 7,
        "the names take {short} of {written} bytes"
    );
}

#[test]
fn the_table_tells_a_reader_each_short_name() {
    let modules = framework_templates();
    let names = ShortNames::of_glsl(&modules);
    let table = names.table();
    let lines: Vec<Vec<&str>> = table
        .lines()
        .map(|line| line.split(' ').collect())
        .collect();
    let of_page = lines.iter().filter(|line| line.len() == 2).count();
    let of_functions = lines.iter().filter(|line| line.len() == 3).count();
    assert_eq!(of_page + of_functions, lines.len(), "{table}");
    assert!(of_page > 0 && of_functions > 0, "{table}");
    let written: BTreeSet<&str> = templates(&modules)
        .flat_map(|template| split(&template.generated.glsl))
        .collect();
    for line in &lines {
        assert!(written.contains(line[1]), "no shader names {}", line[1]);
    }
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

// A variable with the name of a function, a member, a builtin and a variable
// of an inner block.
const SHADOWS: &str = "
struct Edge {
    distance_to: f32,
    softness: f32,
}
const softening: f32 = 0.5;
fn softened(distance_to: f32, edge: Edge) -> f32 {
    let softening = softening * edge.distance_to;
    var total = distance_to * softening;
    if (total > edge.softness) {
        let total = max(edge.softness, 1.0);
        return total;
    }
    total += smoothstep(0.0, edge.softness, distance_to);
    return total;
}
@fragment
fn painted(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let edge = Edge(position.x, position.y);
    let softened = softened(position.z, edge);
    return vec4<f32>(softened);
}
";

#[test]
fn a_name_that_a_function_shares_with_the_text_round_it_keeps_its_meaning() {
    let names = ShortNames::of_wgsl([SHADOWS], []);
    let short = names.shorten(SHADOWS);
    check_wgsl(&short).expect("the short names are still a module");
    let code = |wgsl: &str| -> String {
        let templates = module_templates(wgsl).expect("generates").into_iter();
        templates.map(|template| template.generated.glsl).collect()
    };
    check_same_code(&code(SHADOWS), &code(&short));
}
