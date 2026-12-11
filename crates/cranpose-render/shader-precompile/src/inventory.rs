// Decoder for `CPWGSL01` records emitted into the `cranpose_wgsl` linker section
// by `cranpose_macros::include_wgsl!` under `--cfg cranpose_shader_inventory`.

use crate::analyze::fnv1a_bytes;

/// Eight-byte magic prefix identifying each record inside a `cranpose_wgsl` section.
pub const WGSL_INVENTORY_MAGIC: &[u8; 8] = b"CPWGSL01";

const HEADER_BYTES: usize = 8 + 8 + 4;

/// Deduplicated WGSL module decoded from a `cranpose_wgsl` inventory section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryShader {
    /// Stable 64-bit FNV-1a hash matching `runtime_shader_source_hash`.
    pub source_hash: u64,
    /// Stripped UTF-8 WGSL source bytes produced by `include_wgsl!`.
    pub source: String,
}

/// Parses concatenated `CPWGSL01` records from a raw `cranpose_wgsl` linker
/// section, skipping zero alignment padding bytes between records and returning
/// unique modules ordered by `source_hash`.
pub fn parse_wgsl_inventory(bytes: &[u8]) -> Result<Vec<InventoryShader>, String> {
    let mut modules = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = bytes[cursor..].iter().position(|&byte| byte != 0) {
        let start = cursor + offset;
        let (source_hash, source, next) = decode_record(bytes, start)?;
        insert_unique(&mut modules, source_hash, source)?;
        cursor = next;
    }
    Ok(modules)
}

fn decode_record(bytes: &[u8], start: usize) -> Result<(u64, &str, usize), String> {
    let header_end = checked_end(start, HEADER_BYTES, bytes.len(), "header")?;
    let magic = &bytes[start..start + 8];
    if magic != WGSL_INVENTORY_MAGIC {
        return Err(format!(
            "invalid cranpose_wgsl magic at offset {start}: {magic:?}"
        ));
    }
    let expected_hash = u64::from_le_bytes(read_array::<8>(&bytes[start + 8..start + 16], start)?);
    let len_u32 = u32::from_le_bytes(read_array::<4>(&bytes[start + 16..header_end], start)?);
    let payload_len = usize::try_from(len_u32)
        .map_err(|_| format!("cranpose_wgsl payload length overflow at offset {start}"))?;
    let payload_end = checked_end(header_end, payload_len, bytes.len(), "payload")?;
    let payload = &bytes[header_end..payload_end];
    let actual_hash = fnv1a_bytes(payload);
    if actual_hash != expected_hash {
        return Err(format!(
            "cranpose_wgsl hash mismatch at offset {start}: expected {expected_hash:#018x}, got {actual_hash:#018x}"
        ));
    }
    let source = std::str::from_utf8(payload)
        .map_err(|err| format!("invalid UTF-8 in cranpose_wgsl at offset {start}: {err}"))?;
    Ok((expected_hash, source, payload_end))
}

fn checked_end(start: usize, len: usize, total: usize, kind: &str) -> Result<usize, String> {
    start
        .checked_add(len)
        .filter(|&end| end <= total)
        .ok_or_else(|| format!("truncated cranpose_wgsl {kind} at offset {start}"))
}

fn read_array<const N: usize>(slice: &[u8], offset: usize) -> Result<[u8; N], String> {
    slice
        .try_into()
        .map_err(|_| format!("invalid cranpose_wgsl header slice at offset {offset}"))
}

fn insert_unique(
    modules: &mut Vec<InventoryShader>,
    source_hash: u64,
    source: &str,
) -> Result<(), String> {
    match modules.binary_search_by_key(&source_hash, |item| item.source_hash) {
        Ok(idx) if modules[idx].source == source => Ok(()),
        Ok(_) => Err(format!(
            "cranpose_wgsl hash collision for {source_hash:#018x}"
        )),
        Err(idx) => {
            modules.insert(
                idx,
                InventoryShader {
                    source_hash,
                    source: source.to_owned(),
                },
            );
            Ok(())
        }
    }
}
