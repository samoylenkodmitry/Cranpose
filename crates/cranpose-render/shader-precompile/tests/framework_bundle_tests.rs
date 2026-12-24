use std::path::PathBuf;

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::{LIQUID_GLASS_WGSL, RuntimeShader, specialize_liquid_glass};

fn framework_test_dir(tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "cranpose_framework_{tag}_{}_{stamp}",
        std::process::id()
    ));
    drop(std::fs::remove_dir_all(&dir));
    dir
}

// The framework's shaders, a glass without any feature of its own, and the
// whole text of the glass.
fn framework_with_a_glass(name: &str, target: PrecompileTarget) -> RuntimeShaderBundle {
    let mut glass = RuntimeShader::new(LIQUID_GLASS_WGSL);
    specialize_liquid_glass(&mut glass);
    let mut bundle = RuntimeShaderBundle::new(name).with_target(target);
    bundle.add_framework_runtime_shaders();
    bundle.add_runtime_shader("folded_glass", &glass);
    bundle.add("whole_glass", LIQUID_GLASS_WGSL);
    bundle
}

#[test]
fn framework_runtime_shaders_compile_to_spirv_and_metallib() {
    let dir = framework_test_dir("precompile_test");

    let spv_bundle = framework_with_a_glass("framework_spv", PrecompileTarget::VulkanSpirV);
    let spv = spv_bundle
        .compile_in_memory_bundle(&dir.join("spv"))
        .expect("framework runtime shaders must compile to SPIR-V");
    assert!(
        spv.variants.len() >= 16,
        "expected the built-in runtime shaders and two glasses, got {}",
        spv.variants.len()
    );

    let variant = |name: &str| {
        spv.variants
            .iter()
            .find(|(n, _, _, _)| n == name)
            .map_or_else(|| panic!("missing variant `{name}`"), |(_, _, _, pre)| pre)
    };
    for (name, _, _, pre) in &spv.variants {
        let Some(spirv) = &pre.spirv else {
            continue;
        };
        assert!(spirv.holds(5), "valid SPIR-V for `{name}`");
    }
    let size_of = |name: &str| {
        variant(name)
            .spirv
            .as_ref()
            .map_or(0, |spirv| spirv.to_words().len())
    };
    let whole_len = size_of("whole_glass");
    let folded_len = size_of("folded_glass");
    assert!(
        folded_len > 0 && folded_len * 2 < whole_len,
        "the folded glass ({folded_len} words) must be under half of the whole one ({whole_len} words)"
    );

    // The texts whose draws all set constants.
    for name in [
        "liquid_vibrancy_default",
        "liquid_control_content_default",
        "liquid_glass_general",
    ] {
        assert_eq!(size_of(name), 0, "no draw asks for a module of `{name}`");
    }
    let facts = |name: &str| {
        (
            variant(name).position_independent,
            variant(name).sizes_input,
        )
    };
    assert_eq!(facts("liquid_glass_general"), facts("whole_glass"));

    let report = spv_bundle
        .build_into(&dir.join("codegen"))
        .expect("generate Rust lookup module");
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    assert!(generated.contains("pub fn precompiled_variant("));
    assert!(generated.contains("pub fn precompiled_variants("));

    #[cfg(target_os = "macos")]
    {
        for (name, sdk, target) in [
            ("framework_metal", "macosx", PrecompileTarget::MacOsMetal),
            (
                "framework_ios_sim",
                "iphonesimulator",
                PrecompileTarget::IosSimulatorMetal,
            ),
            ("framework_ios", "iphoneos", PrecompileTarget::IosMetal),
        ] {
            if sdk != "macosx"
                && !std::process::Command::new("xcrun")
                    .args(["-sdk", sdk, "--find", "metal"])
                    .output()
                    .is_ok_and(|out| out.status.success())
            {
                continue;
            }
            let metal_bundle = framework_with_a_glass(name, target);
            let metal = metal_bundle
                .compile_in_memory_bundle(&dir.join(name))
                .unwrap_or_else(|err| {
                    panic!("framework runtime shaders must compile for {name}: {err}")
                });
            let metallib_bytes = metal
                .variants
                .first()
                .and_then(|(_, _, _, pre)| pre.metallib.as_deref())
                .map_or(0, <[u8]>::len);
            assert!(
                metallib_bytes > 1024,
                "non-empty framework .metallib for {name}"
            );
            assert_eq!(metal.variants.len(), spv.variants.len());
        }
    }

    drop(std::fs::remove_dir_all(&dir));
}
