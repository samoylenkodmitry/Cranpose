use std::path::PathBuf;

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};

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

#[test]
fn framework_runtime_shaders_compile_to_spirv_and_metallib() {
    let dir = framework_test_dir("precompile_test");

    let mut spv_bundle =
        RuntimeShaderBundle::new("framework_spv").with_target(PrecompileTarget::VulkanSpirV);
    spv_bundle.add_framework_runtime_shaders();
    let spv = spv_bundle
        .compile_in_memory_bundle(&dir.join("spv"))
        .expect("framework runtime shaders must compile to SPIR-V");
    assert!(
        spv.variants.len() >= 15,
        "expected built-in runtime shaders and Liquid Glass variants, got {}",
        spv.variants.len()
    );

    let size_of = |name: &str| {
        spv.variants
            .iter()
            .find(|(n, _, _, _)| n == name)
            .and_then(|(_, _, _, pre)| pre.spirv.as_deref())
            .map_or_else(|| panic!("missing variant `{name}`"), <[u8]>::len)
    };
    for (name, _, _, pre) in &spv.variants {
        let len = pre.spirv.as_deref().map_or(0, <[u8]>::len);
        assert!(len >= 20 && len % 4 == 0, "valid SPIR-V for `{name}`");
    }
    let general_len = size_of("liquid_glass_general");
    let content_mask_len = size_of("liquid_glass_content_mask_folded");
    assert!(
        content_mask_len * 3 < general_len,
        "folded content-mask Liquid Glass ({content_mask_len} B) must be much smaller than general ({general_len} B)"
    );
    let has_spirv_opt = std::process::Command::new("spirv-opt")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    if has_spirv_opt {
        let default_folded_len = size_of("liquid_glass_default_folded");
        assert!(
            default_folded_len * 2 < general_len,
            "spirv-opt folded Liquid Glass ({default_folded_len} B) must be under half of general ({general_len} B)"
        );
    }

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
            let mut metal_bundle = RuntimeShaderBundle::new(name).with_target(target);
            metal_bundle.add_framework_runtime_shaders();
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

#[test]
fn framework_webgpu_folded_wgsl_shrinks_liquid_glass_presets() {
    let dir = framework_test_dir("web_wgsl_test");

    let mut web_bundle =
        RuntimeShaderBundle::new("framework_web_wgsl").with_target(PrecompileTarget::WebWgsl);
    web_bundle.add(
        "liquid_glass_general",
        cranpose_ui_graphics::LIQUID_GLASS_WGSL,
    );
    web_bundle.add_framework_webgpu_folded_shaders();
    let web = web_bundle
        .compile_in_memory_bundle(&dir)
        .expect("framework folded Liquid Glass presets must compile to WebWgsl");
    let raw_glass_len = cranpose_ui_graphics::LIQUID_GLASS_WGSL.len();
    let emitted_general_len = web
        .variants
        .iter()
        .find(|(n, _, _, _)| n == "liquid_glass_general")
        .and_then(|(_, _, _, pre)| pre.wgsl.as_deref())
        .map_or(0, str::len);
    for (name, _, overrides, pre) in &web.variants {
        let wgsl = pre
            .wgsl
            .as_deref()
            .unwrap_or_else(|| panic!("missing folded WGSL for `{name}`"));
        if name != "liquid_glass_general" {
            assert_ne!(*overrides, 0);
            assert!(
                wgsl.len() < raw_glass_len && wgsl.len() < emitted_general_len,
                "folded WebGPU WGSL for `{name}` ({} B) must shrink below raw ({raw_glass_len} B) and emitted general ({emitted_general_len} B)",
                wgsl.len()
            );
        }
    }
    let default_web_len = web
        .variants
        .iter()
        .find(|(n, _, _, _)| n == "liquid_glass_default_folded")
        .and_then(|(_, _, _, pre)| pre.wgsl.as_deref())
        .map_or(usize::MAX, str::len);
    assert!(
        default_web_len * 100 < emitted_general_len * 55,
        "folded default Liquid Glass WebGPU WGSL ({default_web_len} B) must be under 55% of general ({emitted_general_len} B)"
    );

    drop(std::fs::remove_dir_all(&dir));
}
