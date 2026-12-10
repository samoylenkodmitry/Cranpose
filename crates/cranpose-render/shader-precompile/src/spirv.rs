// Build-time Naga WGSL -> SPIR-V (+ optional safe `spirv-opt` passes) compiler for Vulkan targets.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use naga::back::spv;

use crate::analyze::{AnalyzedShader, fnv1a_bytes};

pub(crate) struct SpirvEntry {
    pub(crate) path: PathBuf,
    pub(crate) library_hash: u64,
}

#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads optional SPIRV_OPT and Android NDK tool paths"
)]
pub(crate) fn find_spirv_opt() -> Option<PathBuf> {
    let explicit = std::env::var("SPIRV_OPT").ok();
    let ndk_home = std::env::var("ANDROID_NDK_HOME").ok();
    let ndk_root = std::env::var("ANDROID_NDK_ROOT").ok();
    let ndk_roots = [ndk_home.as_deref(), ndk_root.as_deref()];
    resolve_spirv_opt(
        explicit.as_deref(),
        &ndk_roots,
        std::env::consts::OS,
        std::env::consts::ARCH,
        spirv_opt_runs,
    )
}

fn spirv_opt_runs(tool: &Path) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn ndk_host_layout(os: &str, arch: &str) -> (&'static [&'static str], &'static str) {
    match (os, arch) {
        ("macos", "aarch64") => (
            &["darwin-aarch64", "darwin-arm64", "darwin-x86_64"],
            "spirv-opt",
        ),
        ("macos", _) => (&["darwin-x86_64"], "spirv-opt"),
        ("linux", "aarch64") => (&["linux-aarch64", "linux-x86_64"], "spirv-opt"),
        ("linux", _) => (&["linux-x86_64"], "spirv-opt"),
        ("windows", "aarch64") => (&["windows-aarch64", "windows-x86_64"], "spirv-opt.exe"),
        ("windows", _) => (&["windows-x86_64"], "spirv-opt.exe"),
        _ => (&[], "spirv-opt"),
    }
}

fn resolve_spirv_opt(
    explicit: Option<&str>,
    ndk_roots: &[Option<&str>],
    os: &str,
    arch: &str,
    mut is_runnable: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path) = explicit
        && !path.is_empty()
        && Path::new(path).is_file()
    {
        return Some(PathBuf::from(path));
    }
    let on_path = Path::new("spirv-opt");
    if is_runnable(on_path) {
        return Some(on_path.to_path_buf());
    }
    let (host_tags, binary) = ndk_host_layout(os, arch);
    for root in ndk_roots.iter().flatten() {
        if root.is_empty() {
            continue;
        }
        let shader_tools = Path::new(root).join("shader-tools");
        for tag in host_tags {
            let candidate = shader_tools.join(tag).join(binary);
            if candidate.is_file() && is_runnable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

const SAFE_OPT_PASSES: &[&str] = &[
    "--target-env=vulkan1.0",
    "--strip-debug",
    "--eliminate-dead-functions",
    "--eliminate-dead-branches",
    "--eliminate-dead-code-aggressive",
    "--eliminate-local-single-block",
    "--eliminate-local-single-store",
    "--convert-local-access-chains",
    "--ssa-rewrite",
    "--ccp",
    "--redundancy-elimination",
    "--combine-access-chains",
    "--simplify-instructions",
    "--eliminate-dead-branches",
    "--eliminate-dead-code-aggressive",
    "--eliminate-dead-const",
];

const INLINE_SPECIALIZED_OPT_PASSES: &[&str] = &[
    "--target-env=vulkan1.0",
    "--strip-debug",
    "--inline-entry-points-exhaustive",
    "--eliminate-dead-functions",
    "--convert-local-access-chains",
    "--eliminate-local-single-block",
    "--eliminate-local-single-store",
    "--ssa-rewrite",
    "--ccp",
    "--simplify-instructions",
    "--eliminate-dead-branches",
    "--eliminate-dead-code-aggressive",
    "--ccp",
    "--simplify-instructions",
    "--eliminate-dead-branches",
    "--redundancy-elimination",
    "--combine-access-chains",
    "--eliminate-dead-code-aggressive",
    "--eliminate-dead-const",
];

fn run_spirv_opt(tool: &Path, passes: &[&str], input: &Path, output: &Path) -> bool {
    Command::new(tool)
        .args(passes)
        .arg(input)
        .arg("-o")
        .arg(output)
        .output()
        .is_ok_and(|out| out.status.success())
}

fn finalize_spv(
    spirv_opt: Option<&Path>,
    specialized: bool,
    tmp_raw: &Path,
    tmp_out: &Path,
    spv_path: &Path,
) -> Result<(), String> {
    if let Some(tool) = spirv_opt {
        // Run targeted dead-code, SSA, and algebraic simplification passes
        // while omitting exhaustive inlining on unspecialized shaders (which
        // can bloat ray-marching loops). For specialized override variants,
        // try inlining so tiny override wrappers fold into dead branches, and
        // keep the inlined result only when it strictly shrinks the module.
        if run_spirv_opt(tool, SAFE_OPT_PASSES, tmp_raw, tmp_out) {
            if specialized {
                let tmp_inlined = tmp_out.with_extension("inlined.spv");
                let keep_inlined =
                    run_spirv_opt(tool, INLINE_SPECIALIZED_OPT_PASSES, tmp_out, &tmp_inlined)
                        && fs::metadata(&tmp_inlined).map_or(u64::MAX, |m| m.len())
                            < fs::metadata(tmp_out).map_or(0, |m| m.len());
                if keep_inlined {
                    drop(fs::remove_file(tmp_raw));
                    drop(fs::remove_file(tmp_out));
                    return fs::rename(&tmp_inlined, spv_path)
                        .map_err(|err| format!("rename `{}` failed: {err}", spv_path.display()));
                }
                drop(fs::remove_file(&tmp_inlined));
            }
            drop(fs::remove_file(tmp_raw));
            return fs::rename(tmp_out, spv_path)
                .map_err(|err| format!("rename `{}` failed: {err}", spv_path.display()));
        }
        drop(fs::remove_file(tmp_out));
    }
    fs::rename(tmp_raw, spv_path)
        .map_err(|err| format!("rename `{}` failed: {err}", spv_path.display()))
}

fn compile_one_spv(
    shader: &AnalyzedShader,
    cache_dir: &Path,
    spirv_opt: Option<&Path>,
) -> Result<SpirvEntry, String> {
    let opt_tag = if spirv_opt.is_some() {
        "safeopt"
    } else {
        "raw"
    };
    let key = fnv1a_bytes(
        format!(
            "spv13:{opt_tag}:{:016x}:{:016x}",
            shader.source_hash, shader.overrides_hash
        )
        .as_bytes(),
    );
    let spv_path = cache_dir.join(format!("s_{key:016x}.spv"));
    if !spv_path.exists() {
        // Match wgpu-hal's Vulkan writer flags (`FORCE_POINT_SIZE` only, no
        // `ADJUST_COORDINATE_SPACE` since Vulkan uses negative viewport height,
        // and no `LABEL_VARYINGS` for Qualcomm Adreno compatibility).
        let options = spv::Options {
            lang_version: (1, 0),
            flags: spv::WriterFlags::FORCE_POINT_SIZE,
            capabilities: None,
            bounds_check_policies: naga::proc::BoundsCheckPolicies {
                index: naga::proc::BoundsCheckPolicy::Restrict,
                buffer: naga::proc::BoundsCheckPolicy::Restrict,
                image_load: naga::proc::BoundsCheckPolicy::Restrict,
                binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
            },
            zero_initialize_workgroup_memory: spv::ZeroInitializeWorkgroupMemoryMode::Polyfill,
            force_loop_bounding: false,
            ..spv::Options::default()
        };
        let words = spv::write_vec(&shader.module, &shader.info, &options, None)
            .map_err(|err| format!("SPIR-V codegen failed for `{}`: {err}", shader.name))?;
        let mut raw_bytes = Vec::with_capacity(words.len() * 4);
        for word in words {
            raw_bytes.extend_from_slice(&word.to_le_bytes());
        }
        let tmp_raw = cache_dir.join(format!("s_{key:016x}.raw.spv"));
        let tmp_out = cache_dir.join(format!("s_{key:016x}.spv.tmp"));
        fs::write(&tmp_raw, &raw_bytes)
            .map_err(|err| format!("write `{}` failed: {err}", tmp_raw.display()))?;
        finalize_spv(
            spirv_opt,
            shader.overrides_hash != 0,
            &tmp_raw,
            &tmp_out,
            &spv_path,
        )?;
    }
    let final_bytes = fs::read(&spv_path)
        .map_err(|err| format!("read `{}` failed: {err}", spv_path.display()))?;
    Ok(SpirvEntry {
        path: spv_path,
        library_hash: fnv1a_bytes(&final_bytes),
    })
}

pub(crate) fn compile_spirv_bundle(
    bundle_name: &str,
    out_dir: &Path,
    shaders: &[AnalyzedShader],
) -> Result<Vec<SpirvEntry>, String> {
    let cache_dir = out_dir.join(format!("{bundle_name}_spv_cache"));
    fs::create_dir_all(&cache_dir)
        .map_err(|err| format!("create `{}` failed: {err}", cache_dir.display()))?;
    let spirv_opt = find_spirv_opt();

    let workers = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .clamp(1, shaders.len().max(1));
    let chunk_size = shaders.len().div_ceil(workers);
    let mut entries: Vec<Option<SpirvEntry>> = (0..shaders.len()).map(|_| None).collect();
    let indexed: Vec<(usize, &AnalyzedShader)> = shaders.iter().enumerate().collect();
    let results: Vec<Result<Vec<(usize, SpirvEntry)>, String>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in indexed.chunks(chunk_size) {
            let cache_dir = &cache_dir;
            let opt = spirv_opt.as_deref();
            handles.push(scope.spawn(move || {
                let mut built = Vec::with_capacity(chunk.len());
                for &(idx, shader) in chunk {
                    let entry = compile_one_spv(shader, cache_dir, opt)?;
                    built.push((idx, entry));
                }
                Ok(built)
            }));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .map_err(|_| "spirv compiler thread panicked".to_owned())?
            })
            .collect()
    });
    for batch in results {
        for (idx, entry) in batch? {
            entries[idx] = Some(entry);
        }
    }
    entries
        .into_iter()
        .map(|entry| entry.ok_or_else(|| "missing compiled SPIR-V entry".to_owned()))
        .collect()
}

#[cfg(test)]
#[path = "tests/spirv_tests.rs"]
mod tests;
