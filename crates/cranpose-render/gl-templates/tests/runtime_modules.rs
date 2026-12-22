use cranpose_gl_templates::{MacroKind, Template, first_screen_glsl, module_templates};
use cranpose_ui_graphics::framework_shaders::{RUNTIME_MODULES, SOURCES_KEY};

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn expand_template(template: &Template, constants: &[(&str, f64)]) -> Result<String, String> {
    let macros: Vec<wgpu_hal::GlslMacro> = template
        .generated
        .macros
        .iter()
        .map(|(name, kind)| wgpu_hal::GlslMacro {
            constant: leak(name.clone()),
            name: leak(format!("CP_{name}")),
            kind: match kind {
                MacroKind::Bool => wgpu_hal::GlslMacroKind::Bool,
                MacroKind::Sint => wgpu_hal::GlslMacroKind::Sint,
                MacroKind::Uint => wgpu_hal::GlslMacroKind::Uint,
                MacroKind::Float => wgpu_hal::GlslMacroKind::Float,
            },
        })
        .collect();
    let hal = wgpu_hal::GlslTemplate {
        entry_point: leak(template.entry_point.clone()),
        stage: template.stage,
        glsl: Box::leak(vec![leak(template.generated.glsl.clone())].into_boxed_slice()),
        macros: Box::leak(macros.into_boxed_slice()),
        blocks: &[],
        textures: &[],
        varyings: &[],
        clip_distance_count: 0,
    };
    let map: naga::back::PipelineConstants = constants
        .iter()
        .map(|&(name, value)| (name.to_owned(), value))
        .collect();
    hal.expand(&map)
}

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
            let default_glsl = expand_template(template, &[])
                .unwrap_or_else(|err| panic!("{name} default expand: {err}"));
            assert!(default_glsl.starts_with("#version 300 es\n"));
            if name == "LIQUID_GLASS" && template.entry_point == "effect_fs" {
                let specialized = expand_template(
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
