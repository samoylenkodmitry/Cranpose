use std::borrow::Cow;

use super::*;
use crate::framework_shaders::{
    RUNTIME_MODULE_IDENTITIES, RUNTIME_MODULES, runtime_module_name, runtime_module_name_by_hash,
};

#[test]
fn runtime_module_identities_match_runtime_modules() {
    assert_eq!(RUNTIME_MODULE_IDENTITIES.len(), RUNTIME_MODULES.len());
    for ((id_name, hash, len), (mod_name, wgsl)) in
        RUNTIME_MODULE_IDENTITIES.iter().zip(RUNTIME_MODULES.iter())
    {
        assert_eq!(id_name, mod_name);
        assert_eq!(*hash, crate::runtime_shader_source_hash(wgsl));
        assert_eq!(*len, wgsl.len());
        assert_eq!(runtime_module_name(*hash, *len), Some(*mod_name));
        assert_eq!(runtime_module_name_by_hash(*hash), Some(*mod_name));
    }
}

#[test]
fn registry_round_trips_sources_precompiled_and_gl_templates() {
    const SRC: &str = "// registry-round-trip-test-shader";
    register_runtime_shader_source(SRC);
    register_runtime_shader_source(SRC);
    let matches = registered_runtime_shader_sources()
        .into_iter()
        .filter(|&s| s == SRC)
        .count();
    assert_eq!(matches, 1);

    const TEST_HASH: u64 = 0x5152_5354_5556_5758;
    const TEST_OVERRIDES: u64 = 0x1122_3344_5566_7788;
    fn provider(source_hash: u64, overrides_hash: u64) -> Option<PrecompiledShader> {
        (source_hash == TEST_HASH && overrides_hash == TEST_OVERRIDES).then_some(
            PrecompiledShader {
                vertex_entry: Cow::Borrowed("fullscreen_vs"),
                fragment_entry: Cow::Borrowed("effect_fs"),
                metallib: None,
                spirv: None,
                wgsl: Some(Cow::Borrowed("// folded")),
                library_hash: 1,
                metal_binary_archive: false,
                position_independent: true,
                sizes_input: false,
            },
        )
    }
    register_runtime_precompiled_provider(provider);
    let found = lookup_registered_precompiled(TEST_HASH, TEST_OVERRIDES).expect("provider hit");
    assert_eq!(found.wgsl.as_deref(), Some("// folded"));

    static TEMPLATES: &[RuntimeGlslTemplate] = &[RuntimeGlslTemplate {
        entry_point: "effect_fs",
        stage: RuntimeGlslStage::Fragment,
        glsl: &["void main(){}"],
        macros: &[],
        blocks: &[],
        textures: &[],
        varyings: &[],
        clip_distance_count: 0,
    }];
    register_runtime_gl_templates("TEST_SHADER", TEST_HASH, 42, TEMPLATES);
    let (name, found_templates) =
        lookup_registered_gl_templates(TEST_HASH, 42).expect("template hit");
    assert_eq!(name, "TEST_SHADER");
    assert_eq!(found_templates, TEMPLATES);
}
