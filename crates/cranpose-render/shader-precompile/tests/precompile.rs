use std::{borrow::Cow, path::PathBuf};

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::{PrecompiledWords, RUNTIME_SHADER_PRELUDE_WGSL};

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

// The files that a generated source includes, in its order.
fn included_files(generated: &str) -> Vec<PathBuf> {
    generated
        .split("include_bytes!(\"")
        .skip(1)
        .map(|rest| PathBuf::from(rest.split('"').next().unwrap_or_default()))
        .collect()
}

#[test]
fn an_app_carries_the_words_of_each_module_in_half_the_space() {
    let out = temp_out_dir("packed");
    let mut bundle = RuntimeShaderBundle::new("packed").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_runtime_shaders();
    let report = bundle.build_into(&out).expect("SPIR-V build");
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    let compiled = bundle
        .compile_in_memory_bundle(&out)
        .expect("the same shaders in memory");
    let carried: Vec<Vec<u8>> = included_files(&generated)
        .iter()
        .map(|file| std::fs::read(file).expect("a file of the bundle"))
        .collect();
    drop(std::fs::remove_dir_all(&out));

    let modules: Vec<Vec<u32>> = compiled
        .variants
        .iter()
        .filter_map(|(_, _, _, shader)| shader.spirv.as_ref())
        .map(PrecompiledWords::to_words)
        .collect();
    let carried_bytes: usize = carried.iter().map(Vec::len).sum();
    let words: usize = modules.iter().map(Vec::len).sum();
    assert!(
        carried_bytes < words * 2,
        "{words} words take {carried_bytes} bytes"
    );
    let unpacked: Vec<Vec<u32>> = carried
        .into_iter()
        .map(|bytes| PrecompiledWords::Packed(Cow::Owned(bytes)).to_words())
        .collect();
    assert_eq!(unpacked, modules);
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

#[test]
fn windows_auto_target_skips_unused_vulkan_spirv() {
    let exe = std::env::current_exe().expect("current test executable");
    let status = std::process::Command::new(exe)
        .args(["--exact", "windows_auto_target_subprocess", "--ignored"])
        .env("CARGO_CFG_TARGET_OS", "windows")
        .env("CARGO_CFG_TARGET_ENV", "msvc")
        .env("CARGO_CFG_TARGET_ARCH", "x86_64")
        .status()
        .expect("spawn windows-target subprocess");
    assert!(status.success(), "windows-target subprocess failed");
}

#[test]
#[ignore = "invoked with CARGO_CFG_TARGET_OS=windows by windows_auto_target_skips_unused_vulkan_spirv"]
fn windows_auto_target_subprocess() {
    let out = temp_out_dir("windows_auto");
    let (a, _) = sample_shaders();
    let mut bundle = RuntimeShaderBundle::new("win_auto");
    bundle.add("first", a);
    let report = bundle.build_into(&out).expect("windows auto build");
    assert_eq!(report.target, PrecompileTarget::WgslOnly);
    drop(std::fs::remove_dir_all(&out));
}

#[cfg(target_os = "macos")]
#[test]
fn metal_binary_archive_accepts_custom_pipeline_descriptors() {
    let has_metal_tt = std::process::Command::new("xcrun")
        .args(["-sdk", "macosx", "--find", "metal-tt"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_metal_tt {
        return;
    }
    let out = temp_out_dir("mtl_descriptors");
    let (a, _) = sample_shaders();
    let mut default_bundle = RuntimeShaderBundle::new("desc_test")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&["applegpu_g15g"]);
    default_bundle.add("first", a.clone());
    let default_report = default_bundle
        .build_into(&out)
        .expect("default archive build");

    let custom = [
        cranpose_shader_precompile::MetalPipelineDescriptor::default(),
        cranpose_shader_precompile::MetalPipelineDescriptor {
            pixel_format: "RGBA16Float".to_owned(),
            blending_enabled: false,
            ..Default::default()
        },
    ];
    let mut custom_bundle = RuntimeShaderBundle::new("desc_test")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&["applegpu_g15g"])
        .with_metal_pipeline_descriptors(&custom);
    custom_bundle.add("first", a.clone());
    let custom_report = custom_bundle
        .build_into(&out)
        .expect("custom archive build");
    assert!(default_report.binary_archive.is_some());
    assert!(custom_report.binary_archive.is_some());
    assert_ne!(default_report.binary_archive, custom_report.binary_archive);

    let invalid = [cranpose_shader_precompile::MetalPipelineDescriptor {
        sample_count: 0,
        ..Default::default()
    }];
    let mut bad_bundle = RuntimeShaderBundle::new("desc_bad")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&["applegpu_g15g"])
        .with_metal_pipeline_descriptors(&invalid);
    bad_bundle.add("first", a);
    let err = bad_bundle
        .build_into(&out)
        .expect_err("sample_count 0 must be rejected");
    assert!(err.contains("sample_count 0"), "{err}");

    drop(std::fs::remove_dir_all(&out));
}
