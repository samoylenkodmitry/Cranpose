use std::path::PathBuf;

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL;

fn temp_out_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "cranpose_shader_precompile_{tag}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp out dir");
    dir
}

fn sample_shaders() -> (String, String) {
    let a = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return v * 0.5 + 0.25; }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let c = helper(input.uv.x);\n\
             return vec4<f32>(c, input.uv.y, u[0].x, 1.0);\n\
         }}\n"
    );
    let b = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return v * 0.75; }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(s.rgb * helper(input.uv.y), s.a);\n\
         }}\n"
    );
    (a, b)
}

#[test]
fn precompiles_vulkan_spirv_bundle_with_static_facts() {
    let out = temp_out_dir("spirv");
    let (a, b) = sample_shaders();
    let mut bundle =
        RuntimeShaderBundle::new("test_spv").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add("first", a).add("second", b);
    let report = bundle.build_into(&out).expect("SPIR-V build");
    assert_eq!(report.target, PrecompileTarget::VulkanSpirV);
    assert_eq!(report.shader_count, 2);
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    assert!(generated.contains("spirv: Some("));
    assert!(generated.contains("position_independent: true"));
    let _ = std::fs::remove_dir_all(&out);
}

#[cfg(target_os = "macos")]
#[test]
fn precompiles_shared_metallib_with_duplicate_helper_names() {
    let out = temp_out_dir("metallib");
    let (a, b) = sample_shaders();
    let mut bundle = RuntimeShaderBundle::new("test_mtl").with_target(PrecompileTarget::MacOsMetal);
    bundle.add("first", a).add("second", b);
    let report = bundle.build_into(&out).expect("MetalLib build");
    assert_eq!(report.target, PrecompileTarget::MacOsMetal);
    assert_eq!(report.shader_count, 2);
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    assert!(generated.contains("const METALLIB: &[u8] = include_bytes!"));
    assert!(generated.contains("cranpose_fs0"));
    assert!(generated.contains("cranpose_fs1"));
    let _ = std::fs::remove_dir_all(&out);
}
