//! The check of an app's shader, and the slot by which a page links it.

use cranpose_shader_passes::{
    AppShader, AppShaderError, AppShaderFacts, AppShaderKind, AppShaderTarget, check_app_shader,
    enable_app_shaders,
};
use naga::ShaderStage;

const VERTEX: &str = "
@vertex
fn fullscreen_vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(index & 1u) * 2 - 1);
    let y = f32(i32(index >> 1u) * 2 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}
";

const EFFECT: &str = "
@group(0) @binding(0) var input_texture: texture_2d<f32>;

@fragment
fn effect_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(input_texture, vec2<i32>(at.xy), 0);
}
";

fn facts(source: &str) -> Result<AppShaderFacts, AppShaderError> {
    AppShader::parse(source, AppShaderKind::Effect, AppShaderTarget::Gl).map(|shader| shader.facts)
}

fn shaded(shade: &str) -> AppShaderFacts {
    let source = format!(
        "struct ShadedSurface {{ color: vec4<f32> }}
        {shade}
        @vertex
        fn mesh_shaded_vs(@location(0) at: vec3<f32>) -> @builtin(position) vec4<f32> {{
            return vec4<f32>(at, 1.0);
        }}
        @fragment
        fn mesh_shaded_fs() -> @location(0) vec4<f32> {{
            return shade(ShadedSurface(vec4<f32>(1.0)));
        }}"
    );
    AppShader::parse(&source, AppShaderKind::ShadedSurface, AppShaderTarget::Gl)
        .unwrap_or_else(|error| panic!("{shade}: {error}"))
        .facts
}

#[test]
fn an_effect_tells_what_its_fragment_stage_reads() {
    let source = format!("{VERTEX}{EFFECT}");
    assert_eq!(
        facts(&source),
        Ok(AppShaderFacts {
            position_independent: false,
            sizes_input: false,
            preserves_alpha: false,
        })
    );
    let sizes = source.replace(
        "return textureLoad(input_texture, vec2<i32>(at.xy), 0);",
        "return vec4<f32>(vec2<f32>(textureDimensions(input_texture)), 0.0, 1.0);",
    );
    assert_eq!(
        facts(&sizes),
        Ok(AppShaderFacts {
            position_independent: true,
            sizes_input: true,
            preserves_alpha: false,
        })
    );
}

#[test]
fn a_refused_shader_tells_why() {
    assert!(matches!(
        facts("this is not wgsl"),
        Err(AppShaderError::Parse(_))
    ));
    assert_eq!(
        facts(EFFECT),
        Err(AppShaderError::MissingEntryPoint {
            stage: ShaderStage::Vertex,
            name: "fullscreen_vs",
        })
    );
    assert_eq!(
        facts(VERTEX),
        Err(AppShaderError::MissingEntryPoint {
            stage: ShaderStage::Fragment,
            name: "effect_fs",
        })
    );
    let unset = format!("{VERTEX}{EFFECT}").replace(
        "texture_2d<f32>;",
        "texture_2d<f32>;\nvar<private> loose: texture_2d<f32>;",
    );
    assert!(matches!(facts(&unset), Err(AppShaderError::Invalid(_))));
}

#[test]
fn a_shader_beyond_webgl_is_refused_for_a_gl_device_alone() {
    let source = format!("{VERTEX}{EFFECT}")
        .replace("return textureLoad", "counters[0] = 1u; return textureLoad");
    let source =
        format!("@group(0) @binding(1) var<storage, read_write> counters: array<u32>;{source}");
    let parse = |target| AppShader::parse(&source, AppShaderKind::Effect, target).map(|_| ());
    assert_eq!(parse(AppShaderTarget::NotGl), Ok(()));
    assert!(matches!(
        parse(AppShaderTarget::Gl),
        Err(AppShaderError::Glsl {
            entry_point: "effect_fs",
            ..
        })
    ));
}

#[test]
fn a_shaded_surface_tells_whether_it_keeps_its_content_opaque() {
    let kept = "fn shade(surface: ShadedSurface) -> vec4<f32> {
        return vec4<f32>(surface.color.rgb * 0.5, surface.color.a);
    }";
    assert!(shaded(kept).preserves_alpha);
    let faded = "fn shade(surface: ShadedSurface) -> vec4<f32> { return surface.color * 0.5; }";
    assert!(!shaded(faded).preserves_alpha);
}

#[test]
fn a_page_checks_a_shader_once_the_check_is_linked() {
    let source = format!("{VERTEX}{EFFECT}");
    let check = || check_app_shader(&source, AppShaderKind::Effect, AppShaderTarget::Gl);

    let refused = check().expect_err("nothing linked the check");
    assert_eq!(refused, AppShaderError::NotEnabled);
    assert!(refused.to_string().contains("enable_app_shaders()"));

    enable_app_shaders();
    enable_app_shaders();
    assert_eq!(check(), facts(&source));
}
