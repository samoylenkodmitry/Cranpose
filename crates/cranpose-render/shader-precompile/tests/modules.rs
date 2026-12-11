use std::{
    env, fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use cranpose_shader_precompile::{CompiledStageKind, PrecompileTarget, ShaderModuleBundle};
use cranpose_ui_graphics::framework_shaders;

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
        framework_shaders::MODULES.len() + 1,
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
        framework_shaders::MODULES.len(),
        "output count must match framework MODULES"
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
