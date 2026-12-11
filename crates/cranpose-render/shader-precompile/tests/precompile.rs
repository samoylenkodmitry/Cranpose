use std::path::PathBuf;

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL;

fn temp_out_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "cranpose_shader_precompile_{tag}_{}",
        std::process::id()
    ));
    drop(std::fs::remove_dir_all(&dir));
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
    drop(std::fs::remove_dir_all(&out));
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
    drop(std::fs::remove_dir_all(&out));
}

#[test]
fn missing_apple_toolchain_returns_error() {
    let empty_path = temp_out_dir("empty_path");
    let exe = std::env::current_exe().expect("current test executable");
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "missing_apple_toolchain_subprocess",
            "--ignored",
            "--nocapture",
        ])
        .env("PATH", &empty_path)
        .env("CARGO_CFG_TARGET_OS", "ios")
        .env("CARGO_CFG_TARGET_ENV", "")
        .env("CARGO_CFG_TARGET_ARCH", "aarch64")
        .status()
        .expect("spawn missing-toolchain subprocess");
    drop(std::fs::remove_dir_all(&empty_path));
    assert!(status.success(), "missing-toolchain subprocess failed");
}

#[test]
#[ignore = "invoked with an empty PATH by missing_apple_toolchain_returns_error"]
fn missing_apple_toolchain_subprocess() {
    let out = temp_out_dir("missing_apple");
    let (a, _) = sample_shaders();

    let mut explicit =
        RuntimeShaderBundle::new("explicit_mtl").with_target(PrecompileTarget::MacOsMetal);
    explicit.add("first", a.clone());
    let build_err = explicit
        .build_into(&out.join("explicit_build"))
        .expect_err("explicit Apple target must fail without Metal toolchain");
    assert!(build_err.contains("Apple Metal toolchain"), "{build_err}");
    let mem_err = explicit
        .compile_in_memory_bundle(&out.join("explicit_mem"))
        .expect_err("explicit in-memory Apple target must fail without Metal toolchain");
    assert!(mem_err.contains("Apple Metal toolchain"), "{mem_err}");

    let mut auto_ios = RuntimeShaderBundle::new("auto_ios");
    auto_ios.add("first", a.clone());
    let auto_err = auto_ios
        .build_into(&out.join("auto_ios"))
        .expect_err("auto iOS target must fail without Metal toolchain");
    assert!(auto_err.contains("Apple Metal toolchain"), "{auto_err}");

    let mut wgsl_only =
        RuntimeShaderBundle::new("wgsl_only").with_target(PrecompileTarget::WgslOnly);
    wgsl_only.add("first", a);
    let report = wgsl_only
        .build_into(&out.join("wgsl_only"))
        .expect("explicit WgslOnly target succeeds without Metal toolchain");
    assert_eq!(report.target, PrecompileTarget::WgslOnly);

    drop(std::fs::remove_dir_all(&out));
}
