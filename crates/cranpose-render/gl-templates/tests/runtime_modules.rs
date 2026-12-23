use cranpose_gl_templates::{first_screen_glsl, module_templates};
use cranpose_ui_graphics::framework_shaders::{RUNTIME_MODULES, SOURCES_KEY};
use support::expand;

mod support;

#[test]
fn runtime_modules_generate_webgl_templates_and_exact_first_screen_glsl() {
    for (name, source) in RUNTIME_MODULES {
        let templates =
            module_templates(source).unwrap_or_else(|error| panic!("{name} templates: {error}"));
        assert_eq!(templates.len(), 2, "{name} has fullscreen_vs and effect_fs");
        for template in &templates {
            assert!(
                template.generated.glsl.starts_with("#version 300 es\n"),
                "{name} {}",
                template.entry_point
            );
            let default_glsl =
                expand(template, &[]).unwrap_or_else(|err| panic!("{name} default expand: {err}"));
            assert!(default_glsl.starts_with("#version 300 es\n"));
            if name == "LIQUID_GLASS" && template.entry_point == "effect_fs" {
                let specialized = expand(
                    template,
                    &[
                        ("GLASS_INTERIOR_GUARD", 1.0),
                        ("GLASS_TAIL_OFF", 1.0),
                        ("GLASS_OPTICAL_STAGE", 0.0),
                        ("GLASS_REFRACTION_MODE", 0.0),
                        ("GLASS_CONTENT_MASK_MODE", 0.0),
                    ],
                )
                .expect("LIQUID_GLASS specialized expand");
                assert!(specialized.starts_with("#version 300 es\n"));
                // A stage of the lens returns its optics before the glass
                // that another pipeline draws over them.
                let stage = expand(template, &[("GLASS_OPTICAL_STAGE", 1.0)])
                    .expect("a lens stage expands");
                assert!(default_glsl.contains("float specular_reflection("));
                assert!(!stage.contains("float specular_reflection("));
            }
        }
    }

    let stages = "\
1x1|app|LIQUID_GLASS|fullscreen_vs|effect_fs|GLASS_INTERIOR_GUARD=1,GLASS_TAIL_OFF=1
1x1|app|LIQUID_VIBRANCY|fullscreen_vs|effect_fs|VIBRANCY_MASK=1
1x1|app|LIQUID_CONTROL_CONTENT|fullscreen_vs|effect_fs|CONTROL_FOREGROUND=0
";
    let exact = first_screen_glsl(&RUNTIME_MODULES, SOURCES_KEY, stages)
        .expect("exact first_screen_glsl for runtime shaders");
    assert!(exact.contains("LIQUID_GLASS|fullscreen_vs|effect_fs|"));
    assert!(exact.contains("LIQUID_VIBRANCY|fullscreen_vs|effect_fs|"));
}

// Naga's locals in `line`, each with whether its type stands before it.
fn locals(line: &str) -> impl Iterator<Item = (&str, bool)> {
    line.match_indices("local_").filter_map(|(start, head)| {
        let digits = start + head.len();
        let end = line
            .get(digits..)?
            .find(|c: char| !c.is_ascii_digit())
            .map_or(line.len(), |length| digits + length);
        let before = line.get(..start)?;
        let declares = ["bool ", "int ", "uint ", "float "]
            .iter()
            .any(|scalar| before.ends_with(scalar))
            || before
                .strip_suffix(' ')
                .is_some_and(|before| before.ends_with(['2', '3', '4']));
        (end > digits).then_some((line.get(start..end)?, declares))
    })
}

// The first line of `glsl` that reads a local outside the block that declares
// it.
fn read_out_of_scope(glsl: &str) -> Option<&str> {
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    glsl.lines().find(|line| {
        for (local, declares) in locals(line) {
            if declares {
                blocks.last_mut().expect("a block").push(local);
            } else if !blocks.iter().flatten().any(|known| *known == local) {
                return true;
            }
        }
        for byte in line.bytes() {
            match byte {
                b'{' => blocks.push(Vec::new()),
                b'}' => drop(blocks.pop()),
                _ => {}
            }
        }
        false
    })
}

#[test]
fn a_constant_that_decides_a_branch_leaves_its_locals_in_scope() {
    for (name, source) in RUNTIME_MODULES {
        let constants = source
            .lines()
            .filter_map(|line| line.strip_prefix("override ")?.split_once(": "));
        for (constant, rest) in constants {
            for value in if rest.starts_with("i32") { 0..4 } else { 1..2 } {
                let program = format!("1x1|app|{name}|fullscreen_vs|effect_fs|{constant}={value}");
                let glsl = first_screen_glsl(&RUNTIME_MODULES, SOURCES_KEY, &program)
                    .unwrap_or_else(|error| panic!("{program}: {error}"));
                assert_eq!(read_out_of_scope(&glsl), None, "{program}");
            }
        }
    }
}
