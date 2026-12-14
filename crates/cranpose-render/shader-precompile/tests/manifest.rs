// End-to-end tests for `CRANPOSE_SHADER_MANIFEST` loading, captured pipeline
// records (`CPF2`/`CPV1` + `RSP5`) decoding, module classification, strict mode,
// and offline SPIR-V / WebGPU WGSL / Apple Metal `MTLBinaryArchive` generation.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(target_os = "macos")]
use cranpose_shader_precompile::{DEFAULT_MACOS_GPU_ARCHS, MetalPipelineDescriptor};
use cranpose_shader_precompile::{
    ManifestBundleConfig, PrecompileTarget, SHADER_MANIFEST_VERSION, ShaderManifest,
    ShaderManifestModule, build_manifest_into, load_shader_manifest, parse_captured_shader_records,
    prepare_manifest_bundles,
};
use cranpose_ui_graphics::{
    GLASS_BLUR_RADIUS_UNIFORM, LIQUID_GLASS_WGSL, RUNTIME_SHADER_PRELUDE_WGSL, RuntimeShader,
    runtime_shader_overrides_hash, runtime_shader_source_hash, specialize_liquid_glass_with_folds,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "cranpose_manifest_test_{tag}_{}_{id}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn encode_rsp5_shaders(entries: &[(u64, &[(&str, f64)])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RSP5");
    // 0 shapes
    out.extend_from_slice(&0u32.to_le_bytes());
    // shaders
    let count = u32::try_from(entries.len()).expect("entry count fits u32");
    out.extend_from_slice(&count.to_le_bytes());
    for &(source_hash, constants) in entries {
        let overrides_hash = if constants.is_empty() {
            0
        } else {
            runtime_shader_overrides_hash(constants.iter().copied())
        };
        out.extend_from_slice(&source_hash.to_le_bytes());
        out.extend_from_slice(&overrides_hash.to_le_bytes());
        let const_count = u16::try_from(constants.len()).expect("constant count fits u16");
        out.extend_from_slice(&const_count.to_le_bytes());
        for &(name, value) in constants {
            let name_len = u8::try_from(name.len()).expect("override name fits u8");
            out.push(name_len);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        // age=0, first_screen=true
        out.push(1);
    }
    // 0 fixed labels
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

fn encode_cpf2(entries: &[(u64, &[(&str, f64)])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"CPF2");
    out.extend_from_slice(b"CPKEY003");
    out.push(1); // backend
    out.extend_from_slice(&1280u32.to_le_bytes());
    out.extend_from_slice(&720u32.to_le_bytes());
    out.extend_from_slice(&encode_rsp5_shaders(entries));
    out
}

fn encode_cpv1(entries: &[(u64, &[(&str, f64)])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"CPV1");
    out.extend_from_slice(b"CPKEY003");
    out.push(1); // backend
    out.extend_from_slice(&encode_rsp5_shaders(entries));
    out
}

fn write_sample_manifest_fixture(dir: &std::path::Path) -> (PathBuf, PathBuf, u64) {
    let standalone_runtime = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         override GAIN: f32 = 1.0;
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let c = textureSample(input_texture, input_sampler, input.uv);
             return vec4<f32>(c.rgb * GAIN, c.a);
         }}"
    );
    let prelude_omitted_body = "
        override SHIFT: f32 = 0.0;
        @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {
            return vec4<f32>(input.uv.x + SHIFT, input.uv.y, 0.25, 1.0);
        }";
    let prelude_full_hash = runtime_shader_source_hash(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}{prelude_omitted_body}"
    ));
    let general_fixed = "
        @vertex fn cover(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
            let p = vec2<f32>(f32((idx << 1u) & 2u), f32(idx & 2u));
            return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
        }
        @fragment fn shade_out(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
            return vec4<f32>(pos.x * 0.001, pos.y * 0.001, 0.5, 1.0);
        }";
    let helper_snippet = "fn helper_mix(a: f32, b: f32) -> f32 { return (a + b) * 0.5; }";
    let material_snippet =
        "fn custom_material(uv: vec2<f32>) -> vec4<f32> { return content_color(uv); }";

    let standalone_hash = runtime_shader_source_hash(&standalone_runtime);
    let glass_hash = runtime_shader_source_hash(LIQUID_GLASS_WGSL);
    let mut glass_shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    glass_shader.set_float(GLASS_BLUR_RADIUS_UNIFORM, 2.0);
    specialize_liquid_glass_with_folds(&mut glass_shader, true);
    let unknown_hash = 0xdead_beef_cafe_babe_u64;

    let mut records = encode_cpf2(&[
        (standalone_hash, &[("GAIN", 2.5)]),
        (glass_hash, glass_shader.overrides()),
    ]);
    records.extend_from_slice(&encode_cpv1(&[
        (prelude_full_hash, &[("SHIFT", 0.25)]),
        (unknown_hash, &[("UNUSED", 1.0)]),
    ]));
    let records_path = dir.join("captured-first-screen.bin");
    fs::write(&records_path, &records).expect("write captured pipeline records");

    let parsed = parse_captured_shader_records(&records).expect("parse captured records");
    assert_eq!(
        parsed.len(),
        4,
        "expected 4 unique captured shader variants across CPF2 + CPV1"
    );

    let manifest = ShaderManifest {
        version: SHADER_MANIFEST_VERSION,
        modules: vec![
            ShaderManifestModule {
                source_hash: standalone_hash,
                source: standalone_runtime,
            },
            ShaderManifestModule {
                source_hash: runtime_shader_source_hash(prelude_omitted_body),
                source: prelude_omitted_body.to_owned(),
            },
            ShaderManifestModule {
                source_hash: runtime_shader_source_hash(general_fixed),
                source: general_fixed.to_owned(),
            },
            ShaderManifestModule {
                source_hash: runtime_shader_source_hash(helper_snippet),
                source: helper_snippet.to_owned(),
            },
            ShaderManifestModule {
                source_hash: runtime_shader_source_hash(material_snippet),
                source: material_snippet.to_owned(),
            },
        ],
        pipeline_records: Some(PathBuf::from("captured-first-screen.bin")),
        metal_pipeline_descriptors: Vec::new(),
    };
    let manifest_path = dir.join("manifest.json");
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    (manifest_path, records_path, unknown_hash)
}

#[test]
fn manifest_classifies_modules_merges_captured_records_and_builds_spirv_and_web() {
    let dir = temp_dir("classify_and_build");
    let (manifest_path, records_path, unknown_hash) = write_sample_manifest_fixture(&dir);

    let loaded = load_shader_manifest(&manifest_path).expect("load manifest");
    assert_eq!(
        loaded.pipeline_records.as_deref(),
        Some(records_path.as_path()),
        "relative pipeline_records path must resolve against manifest directory"
    );

    let spv_out = dir.join("out_spv");
    let report = build_manifest_into(
        &loaded,
        "manifest_runtime_shaders",
        "manifest_fixed_shaders",
        &spv_out,
        &ManifestBundleConfig {
            target: PrecompileTarget::VulkanSpirV,
            strict: false,
            apple_gpu_archs: Vec::new(),
            binary_archive_out_dir: None,
        },
    )
    .expect("build manifest for VulkanSpirV");

    assert_eq!(
        report.runtime_variants, 5,
        "expected 2 default manifest runtime shaders + 3 captured override variants"
    );
    assert_eq!(
        report.captured_variants, 3,
        "expected 3 resolved captured shader variants (standalone, framework glass, prelude-omitted)"
    );
    assert_eq!(
        report.fixed_modules, 1,
        "expected 1 general fixed WGSL module"
    );
    assert_eq!(
        report.skipped_snippets, 2,
        "expected helper and material snippets to be skipped"
    );
    assert_eq!(
        report.unresolved_captured,
        vec![unknown_hash],
        "unknown captured hash should be reported without failing non-strict builds"
    );
    assert!(
        report.runtime_report.generated_rs.is_file(),
        "generated runtime manifest rs file must exist"
    );
    assert!(
        report.module_report.generated_rs.is_file(),
        "generated fixed manifest rs file must exist"
    );

    let prepared_web = prepare_manifest_bundles(
        &loaded,
        "manifest_runtime_web",
        "manifest_fixed_web",
        &ManifestBundleConfig {
            target: PrecompileTarget::WebWgsl,
            strict: false,
            apple_gpu_archs: Vec::new(),
            binary_archive_out_dir: None,
        },
    )
    .expect("prepare manifest for WebWgsl");
    let web_compiled = prepared_web
        .runtime_bundle
        .compile_in_memory_bundle(&dir.join("web_cache"))
        .expect("compile manifest runtime shaders for WebWgsl");
    assert_eq!(
        web_compiled.variants.len(),
        5,
        "all 5 runtime variants must compile for WebWgsl"
    );

    let strict_err = prepare_manifest_bundles(
        &loaded,
        "manifest_strict_rt",
        "manifest_strict_fx",
        &ManifestBundleConfig {
            target: PrecompileTarget::VulkanSpirV,
            strict: true,
            apple_gpu_archs: Vec::new(),
            binary_archive_out_dir: None,
        },
    )
    .err()
    .expect("strict mode must reject unresolved captured shader hashes");
    assert!(
        strict_err.contains("deadbeefcafebabe"),
        "strict error must report missing source hash, got: {strict_err}"
    );

    drop(fs::remove_dir_all(&dir));
}

#[test]
fn manifest_rejects_bad_version_hash_mismatch_and_broken_entry_point() {
    let dir = temp_dir("validation_errors");

    let bad_version_path = dir.join("bad_version.json");
    fs::write(&bad_version_path, r#"{"version": 99, "modules": []}"#).expect("write bad version");
    assert!(
        load_shader_manifest(&bad_version_path).is_err(),
        "unsupported manifest version must fail"
    );

    let bad_hash_path = dir.join("bad_hash.json");
    fs::write(
        &bad_hash_path,
        r#"{"version": 1, "modules": [{"source_hash": 123, "source": "fn f() {}"}]}"#,
    )
    .expect("write bad hash");
    assert!(
        load_shader_manifest(&bad_hash_path).is_err(),
        "mismatched source_hash must fail"
    );

    let broken_shader = "@fragment fn broken() -> @location(0) vec4<f32> { return nonexistent; }";
    let broken_manifest = ShaderManifest {
        version: SHADER_MANIFEST_VERSION,
        modules: vec![ShaderManifestModule {
            source_hash: runtime_shader_source_hash(broken_shader),
            source: broken_shader.to_owned(),
        }],
        pipeline_records: None,
        metal_pipeline_descriptors: Vec::new(),
    };
    assert!(
        prepare_manifest_bundles(
            &broken_manifest,
            "broken_rt",
            "broken_fx",
            &ManifestBundleConfig::default()
        )
        .is_err(),
        "manifest module declaring an entry point with invalid WGSL must fail"
    );

    assert!(
        parse_captured_shader_records(b"BAD!").is_err(),
        "corrupted pipeline records magic must fail"
    );

    drop(fs::remove_dir_all(&dir));
}

#[cfg(target_os = "macos")]
#[test]
fn manifest_stages_metal_binary_archive_with_composition_descriptors() {
    let dir = temp_dir("metal_manifest_archive");
    let custom_shader = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let c = textureSample(input_texture, input_sampler, input.uv);
             return vec4<f32>(c.rgb * 0.85, c.a);
         }}"
    );
    let manifest = ShaderManifest {
        version: SHADER_MANIFEST_VERSION,
        modules: vec![ShaderManifestModule {
            source_hash: runtime_shader_source_hash(&custom_shader),
            source: custom_shader,
        }],
        pipeline_records: None,
        metal_pipeline_descriptors: MetalPipelineDescriptor::cranpose_composition_targets(),
    };
    let out_dir = dir.join("out");
    let staged_dir = dir.join("cranpose-shaders");
    let report = build_manifest_into(
        &manifest,
        "manifest_runtime_shaders",
        "manifest_fixed_shaders",
        &out_dir,
        &ManifestBundleConfig {
            target: PrecompileTarget::MacOsMetal,
            strict: true,
            apple_gpu_archs: vec![DEFAULT_MACOS_GPU_ARCHS[0].to_owned()],
            binary_archive_out_dir: Some(staged_dir.clone()),
        },
    )
    .expect("build Metal manifest with binary archive");

    let expected_archive = staged_dir.join("manifest_runtime_shaders.binary.metallib");
    assert_eq!(
        report.runtime_report.binary_archive.as_deref(),
        Some(expected_archive.as_path()),
        "manifest binary archive must be staged into binary_archive_out_dir"
    );
    assert!(
        expected_archive.is_file(),
        "staged binary archive file must exist on disk"
    );
    assert!(
        !report.runtime_report.binary_archive_archs.is_empty(),
        "binary archive must record compiled Apple GPU archs"
    );

    drop(fs::remove_dir_all(&dir));
}
