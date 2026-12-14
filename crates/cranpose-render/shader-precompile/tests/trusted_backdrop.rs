use cranpose_shader_precompile::{
    TrustedBackdropSourceError, TrustedBackdropWgslError, TrustedBackdropWgslLimits,
    validate_trusted_backdrop_wgsl,
};

const VALID_BACKDROP_WGSL: &str = r"
struct Params {
    tint: vec4<f32>,
    radius: vec4<f32>,
    extra: array<vec4<f32>, 14>,
}

@group(0) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(1) var backdrop_sampler: sampler;
@group(1) @binding(0) var<uniform> params: Params;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOut {
    var out: VertexOut;
    out.pos = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.uv = vec2<f32>(f32(idx & 1u), f32(idx >> 1u));
    return out;
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let base = textureSampleLevel(backdrop_tex, backdrop_sampler, input.uv, 0.0);
    return mix(base, params.tint, params.radius.x);
}
";

#[test]
fn valid_effect_agnostic_256b_backdrop_shader_is_accepted() {
    let facts =
        validate_trusted_backdrop_wgsl(VALID_BACKDROP_WGSL, TrustedBackdropWgslLimits::default())
            .expect("valid 256-byte uniform fragment shader must pass trusted-WGSL verification");

    assert_eq!(
        facts.fragment_entry, "fs_main",
        "verifier must report fragment entry point name"
    );
    assert_eq!(
        facts.uniform_bytes, 256,
        "16 vec4<f32> fields must measure exactly 256 bytes"
    );
    assert_eq!(
        facts.sampled_textures, 1,
        "shader declares exactly 1 sampled 2D backdrop texture"
    );
    assert_eq!(facts.samplers, 1, "shader declares exactly 1 sampler");
    assert!(
        facts.position_independent,
        "shader reads input.uv only and must be marked position-independent"
    );
    assert!(
        !facts.queries_input_size,
        "shader does not call textureDimensions"
    );
}

#[test]
fn uniform_block_over_256_bytes_is_rejected() {
    let oversized = r"
struct TooBig {
    words: array<vec4<f32>, 17>,
}

@group(0) @binding(0) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(1) var backdrop_sampler: sampler;
@group(1) @binding(0) var<uniform> params: TooBig;

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSampleLevel(backdrop_tex, backdrop_sampler, uv, 0.0) * params.words[0u];
}
";

    let err = validate_trusted_backdrop_wgsl(oversized, TrustedBackdropWgslLimits::default())
        .expect_err("272-byte uniform block must be rejected");
    assert_eq!(
        err,
        TrustedBackdropSourceError::Policy(TrustedBackdropWgslError::UniformBlockTooLarge {
            bytes: 272,
            max_bytes: 256,
        }),
        "error must report 272 B against 256 B limit"
    );
}

#[test]
fn storage_buffers_storage_textures_atomics_compute_and_barriers_are_rejected() {
    let storage_buffer = r"
@group(0) @binding(0) var<storage, read_write> leak: array<u32, 4>;

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    leak[0u] = 1u;
    return vec4<f32>(1.0);
}
";
    assert!(
        matches!(
            validate_trusted_backdrop_wgsl(storage_buffer, TrustedBackdropWgslLimits::default()),
            Err(TrustedBackdropSourceError::Policy(
                TrustedBackdropWgslError::StorageAccessForbidden { .. }
            ))
        ),
        "storage buffer writes must be rejected"
    );

    let storage_texture = r"
@group(0) @binding(0) var out_img: texture_storage_2d<rgba8unorm, write>;

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    textureStore(out_img, vec2<i32>(0, 0), vec4<f32>(1.0));
    return vec4<f32>(1.0);
}
";
    assert!(
        matches!(
            validate_trusted_backdrop_wgsl(storage_texture, TrustedBackdropWgslLimits::default()),
            Err(TrustedBackdropSourceError::Policy(
                TrustedBackdropWgslError::StorageAccessForbidden { .. }
            ))
        ),
        "storage textures and textureStore must be rejected"
    );

    let atomic_shader = r"
@group(0) @binding(0) var<storage, read_write> counter: atomic<u32>;

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    let _prev = atomicAdd(&counter, 1u);
    return vec4<f32>(1.0);
}
";
    assert!(
        matches!(
            validate_trusted_backdrop_wgsl(atomic_shader, TrustedBackdropWgslLimits::default()),
            Err(TrustedBackdropSourceError::Policy(
                TrustedBackdropWgslError::AtomicForbidden { .. }
                    | TrustedBackdropWgslError::StorageAccessForbidden { .. }
            ))
        ),
        "atomic operations must be rejected"
    );

    let compute_shader = r"
@compute @workgroup_size(1)
fn cs_main() {}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}
";
    assert!(
        matches!(
            validate_trusted_backdrop_wgsl(compute_shader, TrustedBackdropWgslLimits::default()),
            Err(TrustedBackdropSourceError::Policy(
                TrustedBackdropWgslError::DisallowedStage { .. }
            ))
        ),
        "compute entry points must be rejected"
    );

    let extra_texture = r"
@group(0) @binding(0) var t0: texture_2d<f32>;
@group(0) @binding(1) var t1: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSampleLevel(t0, s, uv, 0.0) + textureSampleLevel(t1, s, uv, 0.0);
}
";
    assert_eq!(
        validate_trusted_backdrop_wgsl(extra_texture, TrustedBackdropWgslLimits::default()),
        Err(TrustedBackdropSourceError::Policy(
            TrustedBackdropWgslError::TooManySampledTextures { count: 2, max: 1 }
        )),
        "declaring more sampled textures than the limit must be rejected"
    );
}
