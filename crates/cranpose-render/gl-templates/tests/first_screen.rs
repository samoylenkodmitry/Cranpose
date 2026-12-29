use cranpose_gl_templates::{
    ShortNames, Template, first_screen_glsl, module_templates, rust_source,
};
use cranpose_ui_graphics::framework_shaders::{MODULES, RUNTIME_MODULES, SOURCES_KEY};

const BLIT: &str = "1080x2340|app|BLIT|blit_vs|blit_fs|";

// The source of `modules` in a debug build.
fn long_names(modules: &[(&str, Vec<Template>)]) -> String {
    rust_source(modules, &ShortNames::default()).expect("the GLSL names each resource")
}

// The file's first `count` fields.
fn fields(mut file: &str, count: usize) -> Option<Vec<&str>> {
    let mut fields = Vec::new();
    while fields.len() < count {
        let (length, rest) = file.split_once(':')?;
        let (field, rest) = rest.split_at_checked(length.parse().ok()?)?;
        fields.push(field);
        file = rest;
    }
    Some(fields)
}

#[test]
fn constant_free_built_in_stages_emit_exact_first_screen_glsl() {
    let stages = "\
412x915|app|GLYPH_ATLAS|glyph_atlas_aligned_vs_main|glyph_atlas_aligned_fs_main|
412x915|app|GLYPH_ATLAS|glyph_atlas_turned_vs_main|glyph_atlas_fs_main|
412x915|app|RRECT_SHADOW|rrect_shadow_vs_main|rrect_shadow_fs_main|
412x915|app|IMAGE|image_rounded_vs_main|image_rounded_fs_main|";
    let file = first_screen_glsl(&MODULES, SOURCES_KEY, stages).unwrap();
    let head = fields(&file, 5).unwrap();
    assert_eq!(head[1], "app");
    assert_eq!(head[2], "4");
    assert_eq!(
        head[3],
        "GLYPH_ATLAS|glyph_atlas_aligned_vs_main|glyph_atlas_aligned_fs_main|"
    );
    assert_eq!(head[4], "412x915");
}

#[test]
fn a_stage_of_a_module_the_framework_lacks_fails_the_file() {
    let error = first_screen_glsl(&MODULES, SOURCES_KEY, "1x1|app|RETIRED|vs|fs|").unwrap_err();
    assert!(error.contains("RETIRED"), "{error}");
}

#[test]
fn a_constant_the_shader_lacks_fails_the_file() {
    let listed = "1x1|app|BLIT|blit_vs|blit_fs|RETIRED_CONSTANT=1";
    let error = first_screen_glsl(&MODULES, SOURCES_KEY, listed).unwrap_err();
    assert!(error.contains("RETIRED_CONSTANT"), "{error}");
}

#[test]
fn a_program_two_runs_listed_is_written_once() {
    let once = first_screen_glsl(&MODULES, SOURCES_KEY, BLIT).unwrap();
    let twice = first_screen_glsl(&MODULES, SOURCES_KEY, &format!("{BLIT}\n\n{BLIT}\n")).unwrap();
    assert_eq!(once, twice);
}

#[test]
fn the_file_names_its_shaders_its_canvas_and_the_sizes_of_each_program() {
    let desktop = BLIT.replace("1080x2340", "2560x1600");
    let file = first_screen_glsl(&MODULES, SOURCES_KEY, &format!("{BLIT}\n{desktop}")).unwrap();
    assert_eq!(
        fields(&file, 5).unwrap(),
        [
            format!("cranpose-first-screen-glsl/4/{SOURCES_KEY}").as_str(),
            "app",
            "1",
            "BLIT|blit_vs|blit_fs|",
            "1080x2340 2560x1600",
        ]
    );
}

#[test]
fn a_program_the_first_screen_did_not_draw_with_names_no_size() {
    let later = BLIT.replace("1080x2340", "");
    let sizes = |stages: &str| {
        let file = first_screen_glsl(&MODULES, SOURCES_KEY, stages).unwrap();
        fields(&file, 5).unwrap()[4].to_owned()
    };
    assert_eq!(sizes(&later), "");
    assert_eq!(sizes(&format!("{later}\n{BLIT}")), "1080x2340");
}

#[test]
fn runs_that_drew_to_two_canvases_name_none() {
    let other = BLIT.replace("|app|", "|other|");
    let file = first_screen_glsl(&MODULES, SOURCES_KEY, &format!("{BLIT}\n{other}")).unwrap();
    assert_eq!(fields(&file, 2).unwrap()[1], "");
}

#[test]
fn the_programs_of_the_apps_own_shaders_end_the_file_as_they_are() {
    let own = "1080x2340|app|GLSL\t#version 300 es\u{b}in vec2 a;\u{b}\t#version 300 es\u{b}int b = 1 | 2;\u{b}\u{b}";
    let desktop = own.replace("1080x2340", "2560x1600");
    let written = |stages: &str| first_screen_glsl(&MODULES, SOURCES_KEY, stages);
    let framework = written(BLIT).unwrap();
    let framework = framework.strip_suffix("1:0").unwrap();
    let file = written(&format!("{own}\n{BLIT}\n{desktop}")).unwrap();
    let end = file.strip_prefix(framework).unwrap();
    let last = fields(end, 4).unwrap();
    assert_eq!(
        last,
        [
            "1",
            "1080x2340 2560x1600",
            "#version 300 es\nin vec2 a;\n",
            "#version 300 es\nint b = 1 | 2;\n\n",
        ]
    );
    assert_eq!(fields(end, 5), None);
    let error = written("1x1|app|GLSL\tone text").unwrap_err();
    assert!(error.contains("one text"), "{error}");
}

#[test]
fn short_circuit_constant_operands_fold_out_dead_branches() {
    let wgsl = "
        override ENABLE_TINT: bool = false;
        override FORCE_OPAQUE: bool = true;
        @group(0) @binding(0) var<uniform> params: vec4<f32>;
        @vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
        @fragment fn fs() -> @location(0) vec4<f32> {
            var color = vec4<f32>(0.1, 0.2, 0.3, 1.0);
            if params.x > 0.5 && ENABLE_TINT {
                color.r = 0.9123;
            }
            if params.y > 0.5 || FORCE_OPAQUE {
                return color;
            }
            return vec4<f32>(0.7654);
        }
    ";
    let out = first_screen_glsl(
        &[("PROBE", wgsl)],
        1,
        "1x1|app|PROBE|vs|fs|ENABLE_TINT=0,FORCE_OPAQUE=1",
    )
    .unwrap();
    assert!(!out.contains("0.9123"), "dead && branch remained:\n{out}");
    assert!(!out.contains("0.7654"), "dead || branch remained:\n{out}");
    assert!(
        !out.contains("local_"),
        "short-circuit local remained:\n{out}"
    );
}

// Whether `glsl` keeps naga's form of `&&` and `||`: a local declared `false`
// that branches set.
fn sets_a_local_by_branches(glsl: &str) -> bool {
    glsl.split("bool local")
        .skip(1)
        .filter_map(|from| from.split(';').next())
        .any(|declaration| declaration.ends_with("=false"))
}

#[test]
fn runtime_short_circuit_locals_collapse_to_inline_operators() {
    let wgsl = "
        @group(0) @binding(0) var<uniform> params: vec4<f32>;
        @vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
        @fragment fn fs() -> @location(0) vec4<f32> {
            if (params.x > 0.2 && params.y > 0.3) || !(params.z > 0.4) {
                return vec4<f32>(1.0);
            }
            return vec4<f32>(0.0);
        }
    ";
    let exact = first_screen_glsl(&[("LOGIC", wgsl)], 1, "1x1|app|LOGIC|vs|fs|").unwrap();
    assert!(exact.contains("&&"), "expected inline &&:\n{exact}");
    assert!(exact.contains("||"), "expected inline ||:\n{exact}");
    assert!(
        !sets_a_local_by_branches(&exact),
        "an operator is still a branch:\n{exact}"
    );

    let templates = module_templates(wgsl).unwrap();
    let generated = long_names(&[("LOGIC", templates)]);
    assert!(
        !sets_a_local_by_branches(&generated),
        "template kept a branch for an operator:\n{generated}"
    );
}

#[test]
fn blur_clamp_and_vibrancy_mask_drop_dead_branches_and_keep_balanced_parens() {
    let blur = first_screen_glsl(
        &MODULES,
        SOURCES_KEY,
        "1x1|app|BLUR|fullscreen_vs|blur_downsample_fs|BLUR_BLOCK=4,BLUR_TILE_MODE=0",
    )
    .unwrap();
    assert!(
        !blur.contains("tiled_sample"),
        "clamp blur kept tiled_sample:\n{blur}"
    );

    let vibrancy = first_screen_glsl(
        &RUNTIME_MODULES,
        SOURCES_KEY,
        "1x1|app|LIQUID_VIBRANCY|fullscreen_vs|effect_fs|VIBRANCY_MASK=1",
    )
    .unwrap();
    assert!(
        !vibrancy.contains("base_ink"),
        "vibrancy mask kept early-return base_ink:\n{vibrancy}"
    );

    let (_, blur_wgsl) = MODULES.iter().find(|(name, _)| *name == "BLUR").unwrap();
    let blur_templates = module_templates(blur_wgsl).unwrap();
    let blur_src = long_names(&[("BLUR", blur_templates)]);
    assert!(
        blur_src.contains("CP_BLUR_TILE_MODE == 2"),
        "missing mirror #if guard"
    );
    assert!(
        blur_src.contains("CP_BLUR_TILE_MODE == 1"),
        "missing repeat #if guard"
    );
    assert!(
        !sets_a_local_by_branches(&blur_src),
        "blur template kept a branch for an operator:\n{blur_src}"
    );

    for &(name, source) in MODULES.iter().chain(RUNTIME_MODULES.iter()) {
        if let Ok(templates) = module_templates(source) {
            for template in templates {
                let text = long_names(&[(name, vec![template.clone()])]);
                let opens = text.bytes().filter(|&b| b == b'(').count();
                let closes = text.bytes().filter(|&b| b == b')').count();
                assert_eq!(
                    opens, closes,
                    "unbalanced parens in {name}::{}",
                    template.entry_point
                );
            }
        }
    }
}
