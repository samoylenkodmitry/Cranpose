use cranpose_shader_precompile::{WGSL_INVENTORY_MAGIC, parse_wgsl_inventory};
use cranpose_ui_graphics::runtime_shader_source_hash;

fn make_record(source: &str) -> Vec<u8> {
    let hash = runtime_shader_source_hash(source);
    let len = u32::try_from(source.len()).expect("test shader fits in u32");
    let mut out = Vec::with_capacity(20 + source.len());
    out.extend_from_slice(WGSL_INVENTORY_MAGIC);
    out.extend_from_slice(&hash.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(source.as_bytes());
    out
}

#[test]
fn parses_padded_records_deduplicates_and_sorts() {
    let first = "@fragment fn effect_fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }\n";
    let second = "@fragment fn effect_fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0); }\n";
    let mut section = vec![0u8; 4];
    section.extend_from_slice(&make_record(first));
    section.extend_from_slice(&[0u8; 7]);
    section.extend_from_slice(&make_record(second));
    section.extend_from_slice(&make_record(first));
    section.extend_from_slice(&[0u8; 3]);

    let decoded = parse_wgsl_inventory(&section).expect("valid inventory section");
    assert_eq!(decoded.len(), 2, "duplicate shader records must collapse");
    assert!(
        decoded[0].source_hash < decoded[1].source_hash,
        "decoded inventory must be ordered by source_hash"
    );
    let mut expected = vec![
        (runtime_shader_source_hash(first), first.to_owned()),
        (runtime_shader_source_hash(second), second.to_owned()),
    ];
    expected.sort_by_key(|(hash, _)| *hash);
    assert_eq!(
        decoded
            .into_iter()
            .map(|item| (item.source_hash, item.source))
            .collect::<Vec<_>>(),
        expected,
        "decoded sources and hashes must match runtime_shader_source_hash"
    );
}

#[test]
fn rejects_corrupted_or_truncated_inventory_sections() {
    let valid = make_record("fn a() {}\n");

    let mut bad_magic = valid.clone();
    bad_magic[7] = b'2';
    let magic_err = parse_wgsl_inventory(&bad_magic).expect_err("bad magic must fail");
    assert!(magic_err.contains("magic"), "{magic_err}");

    let mut bad_hash = valid.clone();
    bad_hash[8] ^= 0xFF;
    let hash_err = parse_wgsl_inventory(&bad_hash).expect_err("hash mismatch must fail");
    assert!(hash_err.contains("hash mismatch"), "{hash_err}");

    let truncated = &valid[..valid.len() - 1];
    let trunc_err = parse_wgsl_inventory(truncated).expect_err("truncated payload must fail");
    assert!(trunc_err.contains("truncated"), "{trunc_err}");
}
