use std::borrow::Cow;

use cranpose_shader_precompile::{
    ExternalShaderOutput, ExternalStageOutput, ExternalStageTarget, PrecompileTarget,
    RuntimeShaderBundle, ShaderModuleBundle,
};
use cranpose_ui_graphics::{
    PrecompiledStagePayload, PrecompiledWords, canonical_shader_overrides_hash,
    runtime_shader_source_hash,
};

const SAMPLE_WGSL: &str = r"
@group(0) @binding(0) var input_tex: texture_2d<f32>;
@group(0) @binding(1) var input_sampler: sampler;

struct EffectUniforms {
    resolution: vec2<f32>,
    inv_resolution: vec2<f32>,
    params: array<vec4<f32>, 8>,
};
@group(0) @binding(2) var<uniform> uniforms: EffectUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn fullscreen_vs(@builtin(vertex_index) idx: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(3.0, 1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(p[idx], 0.0, 1.0);
    out.uv = out.pos.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    return out;
}

@fragment
fn effect_fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(input_tex, input_sampler, in.uv);
}
";

#[test]
fn external_precompile_emits_binary_words_and_folded_wgsl() {
    let mut bundle = RuntimeShaderBundle::new("ext_test");
    bundle.add("bin_shader", SAMPLE_WGSL);
    bundle.add("wgsl_shader", SAMPLE_WGSL);

    let compiled = bundle
        .compile_with_external(|input| {
            assert!(input.position_independent);
            assert!(!input.sizes_input);
            if input.name == "bin_shader" {
                Ok(ExternalShaderOutput::BinaryWords {
                    vertex_entry: "fullscreen_vs".to_owned(),
                    fragment_entry: "effect_fs".to_owned(),
                    bytes: vec![0x75, 0x00, 0x53, 0x41, 0x01, 0x00, 0x00, 0x00],
                })
            } else {
                Ok(ExternalShaderOutput::FoldedWgsl {
                    vertex_entry: "fullscreen_vs".to_owned(),
                    fragment_entry: "effect_fs".to_owned(),
                    source: SAMPLE_WGSL.to_owned(),
                })
            }
        })
        .expect("external compile succeeds");

    assert_eq!(compiled.shaders.len(), 2);
    let bin = &compiled.shaders[0].2;
    assert_eq!(
        bin.spirv,
        Some(PrecompiledWords::Plain(Cow::Borrowed(&[
            0x75, 0x00, 0x53, 0x41, 0x01, 0x00, 0x00, 0x00
        ])))
    );
    assert!(bin.wgsl.is_none());
    assert_ne!(bin.library_hash, 0);

    let wgsl = &compiled.shaders[1].2;
    assert!(wgsl.spirv.is_none());
    assert!(
        wgsl.wgsl
            .as_deref()
            .is_some_and(|s| s.contains("effect_fs"))
    );

    let out_dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cranpose_ext_precompile_{}", std::process::id()));
    let report = bundle
        .build_into_with_external(&out_dir, |input| {
            if input.name == "bin_shader" {
                Ok(ExternalShaderOutput::BinaryWords {
                    vertex_entry: "fullscreen_vs".to_owned(),
                    fragment_entry: "effect_fs".to_owned(),
                    bytes: vec![1, 2, 3, 4],
                })
            } else {
                Ok(ExternalShaderOutput::FoldedWgsl {
                    vertex_entry: "fullscreen_vs".to_owned(),
                    fragment_entry: "effect_fs".to_owned(),
                    source: SAMPLE_WGSL.to_owned(),
                })
            }
        })
        .expect("build_into_with_external succeeds");
    assert_eq!(report.target, PrecompileTarget::External);
    assert_eq!(report.shader_count, 2);
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    assert!(generated.contains("EXT_BIN_0"));
    assert!(generated.contains("EXT_WGSL_1"));
    drop(std::fs::remove_dir_all(&out_dir));
}

#[test]
fn external_precompile_rejects_unaligned_binary_and_direct_build() {
    let mut bundle = RuntimeShaderBundle::new("ext_bad").with_target(PrecompileTarget::External);
    bundle.add("bad", SAMPLE_WGSL);

    let err = bundle
        .compile_with_external(|_| {
            Ok(ExternalShaderOutput::BinaryWords {
                vertex_entry: "fullscreen_vs".to_owned(),
                fragment_entry: "effect_fs".to_owned(),
                bytes: vec![1, 2, 3],
            })
        })
        .expect_err("unaligned payload must fail");
    assert!(err.contains("4-byte aligned"));

    let out_dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cranpose_ext_bad_{}", std::process::id()));
    let direct_err = bundle
        .build_into(&out_dir)
        .expect_err("PrecompileTarget::External without callback must fail");
    assert!(
        direct_err.contains("build_into_with_external"),
        "expected external builder guidance, got: {direct_err}"
    );
    drop(std::fs::remove_dir_all(&out_dir));
}

const OVERRIDE_STAGE_WGSL: &str = r"
override GAIN: f32 = 1.0;

@vertex
fn stage_vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(idx), 0.0, 0.0, 1.0);
}

@fragment
fn stage_fs() -> @location(0) vec4<f32> {
    return vec4<f32>(GAIN, 0.25, 0.5, 1.0);
}
";

#[test]
fn external_module_stages_stamp_unified_key_and_separate_targets() {
    let mut bundle = ShaderModuleBundle::new("ext_stages");
    bundle.add_specialized("tinted", OVERRIDE_STAGE_WGSL, &[("GAIN", 0.75)]);

    let sm89 = ExternalStageTarget::new("crnp-v1", "nv-sm89");
    let sm86 = ExternalStageTarget::new("crnp-v1", "nv-sm86");
    let stages_89 = bundle
        .compile_with_external(&sm89, |input| {
            assert_eq!(
                input.key.source_hash,
                runtime_shader_source_hash(OVERRIDE_STAGE_WGSL),
                "source_hash must match WGSL source"
            );
            assert_eq!(
                input.key.overrides_hash,
                canonical_shader_overrides_hash(&[("GAIN", 0.75)]),
                "overrides_hash must match canonicalized override constants"
            );
            assert_eq!(
                input.key.compiler_id.as_ref(),
                "crnp-v1",
                "compiler_id must be stamped on ExternalStageInput::key"
            );
            assert_eq!(
                input.key.target.as_ref(),
                "nv-sm89",
                "target must be stamped on ExternalStageInput::key"
            );
            Ok(ExternalStageOutput::BinaryWords {
                compiled_entry: format!("sm89_{}", input.key.entry),
                bytes: vec![0x43, 0x52, 0x4E, 0x50, 0x89, 0x00, 0x00, 0x00],
            })
        })
        .expect("compile_with_external succeeds for sm89");

    let stages_86 = bundle
        .compile_with_external(&sm86, |input| {
            Ok(ExternalStageOutput::FoldedWgsl {
                compiled_entry: input.key.entry.to_string(),
                source: OVERRIDE_STAGE_WGSL.to_owned(),
            })
        })
        .expect("compile_with_external succeeds for sm86");

    assert_eq!(stages_89.len(), 2, "vertex and fragment stages emitted");
    assert_eq!(stages_86.len(), 2, "vertex and fragment stages emitted");
    assert_ne!(
        stages_89[0].0, stages_86[0].0,
        "distinct GPU targets must never collide on stage keys"
    );
    assert!(
        matches!(
            stages_89[0].1.payload,
            PrecompiledStagePayload::BinaryWords(_)
        ),
        "sm89 stage must preserve BinaryWords payload"
    );
    assert!(
        matches!(stages_86[0].1.payload, PrecompiledStagePayload::Wgsl(_)),
        "sm86 stage must preserve FoldedWgsl payload"
    );

    let out_dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cranpose_ext_stages_{}", std::process::id()));
    let report = bundle
        .build_into_with_external(&out_dir, &sm89, |input| {
            Ok(ExternalStageOutput::BinaryWords {
                compiled_entry: format!("sm89_{}", input.key.entry),
                bytes: vec![0x43, 0x52, 0x4E, 0x50, 0x89, 0x00, 0x00, 0x00],
            })
        })
        .expect("build_into_with_external succeeds");
    assert_eq!(report.stage_count, 2, "two stage rows generated");
    let generated = std::fs::read_to_string(&report.generated_rs).expect("read generated rs");
    assert!(
        generated.contains("\"crnp-v1\"") && generated.contains("\"nv-sm89\""),
        "generated stage table must stamp external compiler_id and target"
    );
    drop(std::fs::remove_dir_all(&out_dir));

    let empty_target = ExternalStageTarget::new("", "nv-sm89");
    let err = bundle
        .compile_with_external(&empty_target, |_| {
            Ok(ExternalStageOutput::FoldedWgsl {
                compiled_entry: "stage_vs".to_owned(),
                source: OVERRIDE_STAGE_WGSL.to_owned(),
            })
        })
        .expect_err("empty compiler_id must be rejected");
    assert!(
        err.contains("compiler_id"),
        "expected compiler_id validation error, got: {err}"
    );
}
