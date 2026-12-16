// Build-time pre-folded, compacted WGSL emitter for WebGPU targets.

use std::{
    fs,
    path::{Path, PathBuf},
};

use naga::back::wgsl;

use crate::analyze::{AnalyzedShader, fnv1a_bytes};

pub(crate) struct WebWgslEntry {
    pub(crate) path: PathBuf,
    pub(crate) library_hash: u64,
}

fn compact_wgsl(source: &str) -> String {
    let is_delim = |b: u8| {
        matches!(
            b,
            b',' | b';' | b':' | b'{' | b'}' | b'(' | b')' | b'=' | b'&' | b'|' | b'!'
        )
    };
    let is_op = |b: u8| {
        matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|'
        )
    };
    let mut out = String::with_capacity(source.len());
    for line in source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if line.starts_with("override ") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let bytes = line.as_bytes();
        let mut idx = 0;
        let mut prev = 0u8;
        while idx < bytes.len() {
            let b = bytes[idx];
            if b == b' ' {
                let next = bytes.get(idx + 1).copied().unwrap_or(0);
                if (is_delim(prev) || is_delim(next)) && !(is_op(prev) && is_op(next)) {
                    idx += 1;
                    continue;
                }
                if !matches!(prev, b'+' | b'-' | b'*' | b'/')
                    && matches!(next, b'+' | b'-' | b'*' | b'/')
                    && bytes.get(idx + 2) == Some(&b' ')
                    && let Some(&after) = bytes.get(idx + 3)
                    && !matches!(after, b'+' | b'-' | b'*' | b'/')
                {
                    out.push(char::from(next));
                    out.push(char::from(after));
                    prev = after;
                    idx += 4;
                    continue;
                }
            }
            out.push(char::from(b));
            prev = b;
            idx += 1;
        }
        out.push('\n');
    }
    out
}

fn emit_one_wgsl(shader: &AnalyzedShader, cache_dir: &Path) -> Result<WebWgslEntry, String> {
    let key = fnv1a_bytes(
        format!(
            "wgsl2:{:016x}:{:016x}",
            shader.source_hash, shader.overrides_hash
        )
        .as_bytes(),
    );
    let wgsl_path = cache_dir.join(format!("w_{key:016x}.wgsl"));
    if !wgsl_path.exists() {
        let written = wgsl::write_string(&shader.module, &shader.info, wgsl::WriterFlags::empty())
            .map_err(|err| format!("WGSL codegen failed for `{}`: {err}", shader.name))?;
        let compact = compact_wgsl(&written);
        // Verify the emitted WGSL re-parses and validates cleanly for WebGPU.
        let reparsed = naga::front::wgsl::parse_str(&compact)
            .map_err(|err| format!("emitted WGSL re-parse failed for `{}`: {err}", shader.name))?;
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&reparsed).map_err(|err| {
            format!(
                "emitted WGSL re-validation failed for `{}`: {err}",
                shader.name
            )
        })?;
        let tmp = cache_dir.join(format!("w_{key:016x}.wgsl.tmp"));
        fs::write(&tmp, &compact)
            .map_err(|err| format!("write `{}` failed: {err}", tmp.display()))?;
        fs::rename(&tmp, &wgsl_path)
            .map_err(|err| format!("rename `{}` failed: {err}", wgsl_path.display()))?;
    }
    let bytes = fs::read(&wgsl_path)
        .map_err(|err| format!("read `{}` failed: {err}", wgsl_path.display()))?;
    Ok(WebWgslEntry {
        path: wgsl_path,
        library_hash: fnv1a_bytes(&bytes),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebWgslSelection {
    All,
    SpecializedOnly,
}

pub(crate) fn compile_web_wgsl_bundle(
    bundle_name: &str,
    out_dir: &Path,
    shaders: &[AnalyzedShader],
    selection: WebWgslSelection,
) -> Result<Vec<Option<WebWgslEntry>>, String> {
    let cache_dir = out_dir.join(format!("{bundle_name}_wgsl_cache"));
    fs::create_dir_all(&cache_dir)
        .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
    shaders
        .iter()
        .map(|shader| {
            if selection == WebWgslSelection::SpecializedOnly && shader.overrides_hash == 0 {
                Ok(None)
            } else {
                emit_one_wgsl(shader, &cache_dir).map(Some)
            }
        })
        .collect()
}
