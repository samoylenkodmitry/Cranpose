use cranpose_shader_precompile::{ExternalShaderOutput, PrecompileTarget, RuntimeShaderBundle};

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
        bin.spirv.as_deref(),
        Some(&[0x75, 0x00, 0x53, 0x41, 0x01, 0x00, 0x00, 0x00][..])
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
    assert!(direct_err.contains("build_into_with_external"));
    drop(std::fs::remove_dir_all(&out_dir));
}
