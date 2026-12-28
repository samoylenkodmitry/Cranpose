use std::{
    env, fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use cranpose_shader_precompile::{CompiledStageKind, PrecompileTarget, ShaderModuleBundle};
use cranpose_ui_graphics::framework_shaders;

const FRAMEWORK_MODULES: usize =
    framework_shaders::MODULES.len() + framework_shaders::MODULES_WITHOUT_WEBGL.len();

const COMPUTE_WGSL: &str = "
@group(0) @binding(0) var<storage, read_write> out_buf: array<u32>;
@compute @workgroup_size(1)
fn fill_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    out_buf[gid.x] = gid.x + 1u;
}
";

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after UNIX epoch")
        .as_nanos();
    env::temp_dir().join(format!(
        "cranpose_mod_precompile_{label}_{}_{nanos}",
        std::process::id()
    ))
}

#[test]
fn compiles_all_framework_fixed_modules_and_compute_to_spirv() {
    let out = temp_dir("spirv");
    let mut bundle =
        ShaderModuleBundle::new("fixed_spirv").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_fixed_shaders();
    bundle.add("FILL_COMPUTE", COMPUTE_WGSL);
    let compiled = bundle
        .compile_in_memory(&out)
        .expect("all fixed framework modules and compute shader must compile to SPIR-V");
    drop(fs::remove_dir_all(&out));

    assert_eq!(
        compiled.len(),
        FRAMEWORK_MODULES + 1,
        "output count must match registered modules"
    );
    for module in &compiled {
        let bytes = module
            .spirv
            .as_deref()
            .expect("VulkanSpirV module must carry SPIR-V bytes");
        assert!(
            bytes.len() >= 20 && bytes.len().is_multiple_of(4),
            "SPIR-V length for `{}` must be valid",
            module.name
        );
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        assert_eq!(
            magic, 0x0723_0203,
            "SPIR-V magic mismatch for `{}`",
            module.name
        );
        assert!(
            !module.entry_points.is_empty(),
            "module `{}` must report entry points",
            module.name
        );
    }
    let compute = compiled.last().expect("compute module entry present");
    assert_eq!(
        compute.entry_points.len(),
        1,
        "compute shader must have one entry point"
    );
    assert_eq!(
        compute.entry_points[0].stage,
        CompiledStageKind::Compute,
        "compute entry stage must be Compute"
    );
    assert_eq!(
        compute.entry_points[0].wgsl_name, "fill_cs",
        "compute entry name must match WGSL source"
    );
}

// Two programs of one source with the same constants differ by their entry
// points alone. The second one is built where the first one's files lie.
#[test]
fn programs_of_one_source_keep_their_own_entry_points() {
    const SOURCE: &str = "
@fragment fn first_fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }
@fragment fn second_fs() -> @location(0) vec4<f32> { return vec4<f32>(0.5); }
";
    for target in [PrecompileTarget::VulkanSpirV, PrecompileTarget::WebWgsl] {
        let out = temp_dir("entries");
        for entry in ["first_fs", "second_fs"] {
            let mut bundle = ShaderModuleBundle::new("entries").with_target(target);
            bundle.add_specialized_entries(entry, SOURCE, &[], &[entry]);
            let compiled = bundle.compile_in_memory(&out).expect("one program");
            let module = &compiled[0];
            let program = module
                .spirv
                .as_deref()
                .or_else(|| module.wgsl.as_deref().map(str::as_bytes))
                .expect("a program in either format");
            assert!(
                program
                    .windows(entry.len())
                    .any(|part| part == entry.as_bytes()),
                "the program of `{entry}` holds another entry point, {target:?}"
            );
        }
        drop(fs::remove_dir_all(&out));
    }
}

#[test]
fn compiles_all_framework_fixed_modules_to_web_wgsl() {
    let out = temp_dir("web_wgsl");
    let mut bundle = ShaderModuleBundle::new("fixed_web").with_target(PrecompileTarget::WebWgsl);
    bundle.add_framework_fixed_shaders();
    let compiled = bundle
        .compile_in_memory(&out)
        .expect("all fixed framework modules must compile to WebWgsl");
    drop(fs::remove_dir_all(&out));

    assert_eq!(
        compiled.len(),
        FRAMEWORK_MODULES,
        "output count must match the framework's modules"
    );
    for module in &compiled {
        let wgsl = module
            .wgsl
            .as_deref()
            .expect("WebWgsl module must emit WGSL text");
        assert!(!wgsl.is_empty(), "WGSL text empty for `{}`", module.name);
        assert_ne!(
            module.library_hash, 0,
            "library_hash must be non-zero for `{}`",
            module.name
        );
    }
}

#[test]
fn rejects_wgsl_module_with_zero_entry_points() {
    let out = temp_dir("empty_ep");
    let mut bundle = ShaderModuleBundle::new("empty_ep").with_target(PrecompileTarget::WgslOnly);
    bundle.add(
        "HELPER_ONLY",
        "fn helper(x: f32) -> f32 { return x * 2.0; }\n",
    );
    let err = bundle
        .compile_in_memory(&out)
        .expect_err("module without entry points must be rejected");
    drop(fs::remove_dir_all(&out));
    assert!(
        err.contains("no shader entry points"),
        "unexpected error message: {err}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn compiles_all_framework_fixed_modules_and_compute_to_metallib() {
    let has_metal = std::process::Command::new("xcrun")
        .args(["--sdk", "macosx", "--find", "metal"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_metal {
        return;
    }
    let out = temp_dir("metallib");
    let mut bundle =
        ShaderModuleBundle::new("fixed_metal").with_target(PrecompileTarget::MacOsMetal);
    bundle.add_framework_fixed_shaders();
    bundle.add("FILL_COMPUTE", COMPUTE_WGSL);
    let compiled = bundle
        .compile_in_memory(&out)
        .expect("all fixed framework modules and compute shader must compile to metallib");
    drop(fs::remove_dir_all(&out));

    let mut symbols = std::collections::BTreeSet::new();
    for module in &compiled {
        let bytes = module
            .metallib
            .as_deref()
            .expect("MacOsMetal module must carry metallib bytes");
        assert!(
            bytes.starts_with(b"MTLB"),
            "metallib magic mismatch for `{}`",
            module.name
        );
        for ep in &module.entry_points {
            assert!(
                symbols.insert(ep.compiled_name.clone()),
                "duplicate compiled Metal symbol `{}`",
                ep.compiled_name
            );
        }
    }
}

#[test]
fn builds_framework_fixed_core_shaders_with_unified_stage_keys() {
    let out = temp_dir("fixed_core_spirv");
    let mut bundle =
        ShaderModuleBundle::new("framework_fixed_test").with_target(PrecompileTarget::VulkanSpirV);
    bundle.add_framework_fixed_core_shaders();
    let report = bundle
        .build_into(&out)
        .expect("framework fixed core shaders must build to SPIR-V");
    assert_eq!(
        report.target,
        PrecompileTarget::VulkanSpirV,
        "explicit VulkanSpirV target must resolve to VulkanSpirV"
    );
    assert!(
        report.module_count >= 24,
        "expected fixed core modules plus blur/blit/projective variants, got {}",
        report.module_count
    );
    assert!(
        report.stage_count >= 50,
        "expected per-entry stage rows across all fixed core shaders, got {}",
        report.stage_count
    );
    let generated = fs::read_to_string(&report.generated_rs).expect("read generated stage module");
    assert!(
        generated.contains("pub fn precompiled_stage("),
        "generated code must expose precompiled_stage lookup"
    );
    assert!(
        generated.contains("\"naga-spv\"") && generated.contains("\"vulkan-spirv\""),
        "generated stage table must stamp unified compiler_id and target"
    );
    assert!(
        generated.contains("\"blur_downsample_fs\"") && generated.contains("\"blit_fs\""),
        "generated stage table must include specialized fixed shader entry points"
    );
    drop(fs::remove_dir_all(&out));
}

#[cfg(target_os = "macos")]
#[test]
fn builds_framework_fixed_core_shaders_to_metallib_stage_table() {
    let has_metal = std::process::Command::new("xcrun")
        .args(["--sdk", "macosx", "--find", "metal"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !has_metal {
        return;
    }
    let out = temp_dir("fixed_core_metal");
    let mut bundle =
        ShaderModuleBundle::new("framework_fixed_metal").with_target(PrecompileTarget::MacOsMetal);
    bundle.add_framework_fixed_core_shaders();
    let report = bundle
        .build_into(&out)
        .expect("framework fixed core shaders must build to MetalLib");
    assert_eq!(
        report.target,
        PrecompileTarget::MacOsMetal,
        "explicit MacOsMetal target must resolve to MacOsMetal"
    );
    assert!(
        report.stage_count >= 50,
        "expected per-entry stage rows for Metal fixed core shaders, got {}",
        report.stage_count
    );
    let generated = fs::read_to_string(&report.generated_rs).expect("read generated Metal module");
    assert!(
        generated.contains("const METALLIB: &[u8] = include_bytes!("),
        "Metal stage bundle must embed one shared metallib archive"
    );
    assert!(
        generated.contains("\"naga-msl\"") && generated.contains("\"macos-metal\""),
        "Metal stage table must stamp unified compiler_id and target"
    );
    drop(fs::remove_dir_all(&out));
}
