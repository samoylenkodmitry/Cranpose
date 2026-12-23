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
