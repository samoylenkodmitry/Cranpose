// Build-time Naga WGSL -> SPIR-V (+ optional safe `spirv-opt` passes) compiler for Vulkan targets.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use cranpose_ui_graphics::PrecompiledWords;
use naga::back::spv;

use crate::analyze::{AnalyzedShader, fnv1a_bytes};

pub(crate) struct SpirvEntry {
    pub(crate) path: PathBuf,
    // The same words as an app carries them.
    pub(crate) packed_path: PathBuf,
    pub(crate) library_hash: u64,
}

#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads optional SPIRV_OPT, Vulkan SDK, and Android SDK/NDK paths"
)]
pub(crate) fn find_spirv_opt() -> Option<PathBuf> {
    let explicit = std::env::var("SPIRV_OPT").ok();
    let ndk_home = std::env::var("ANDROID_NDK_HOME").ok();
    let ndk_root = std::env::var("ANDROID_NDK_ROOT").ok();
    let ndk_plain = std::env::var("ANDROID_NDK").ok();
    let vulkan_sdk = std::env::var("VULKAN_SDK").ok();
    let android_home = std::env::var("ANDROID_HOME").ok();
    let android_sdk_root = std::env::var("ANDROID_SDK_ROOT").ok();
    let default_sdk = default_android_sdk_dir(std::env::consts::OS);
    let ndk_roots = [
        ndk_home.as_deref(),
        ndk_root.as_deref(),
        ndk_plain.as_deref(),
    ];
    let sdk_roots = [
        android_home.as_deref(),
        android_sdk_root.as_deref(),
        default_sdk.as_deref(),
    ];
    resolve_spirv_opt_with_sdks(
        explicit.as_deref(),
        &ndk_roots,
        vulkan_sdk.as_deref(),
        &sdk_roots,
        std::env::consts::OS,
        std::env::consts::ARCH,
        spirv_opt_runs,
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate locates default Android SDK dir when env vars are unset"
)]
fn default_android_sdk_dir(os: &str) -> Option<String> {
    match os {
        "macos" => std::env::var("HOME")
            .ok()
            .map(|home| format!("{home}/Library/Android/sdk")),
        "linux" => std::env::var("HOME")
            .ok()
            .map(|home| format!("{home}/Android/Sdk")),
        "windows" => std::env::var("LOCALAPPDATA")
            .ok()
            .map(|local| format!(r"{local}\Android\Sdk")),
        _ => None,
    }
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

#[cfg(test)]
fn resolve_spirv_opt(
    explicit: Option<&str>,
    ndk_roots: &[Option<&str>],
    os: &str,
    arch: &str,
    is_runnable: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    resolve_spirv_opt_with_sdks(explicit, ndk_roots, None, &[], os, arch, is_runnable)
}

fn find_in_ndk_root(
    root: &Path,
    host_tags: &[&str],
    binary: &str,
    is_runnable: &mut impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    let shader_tools = root.join("shader-tools");
    for tag in host_tags {
        let candidate = shader_tools.join(tag).join(binary);
        if candidate.is_file() && is_runnable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn resolve_spirv_opt_with_sdks(
    explicit: Option<&str>,
    ndk_roots: &[Option<&str>],
    vulkan_sdk: Option<&str>,
    sdk_roots: &[Option<&str>],
    os: &str,
    arch: &str,
    mut is_runnable: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    if explicit == Some(SPIRV_OPT_NONE) {
        return None;
    }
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
        if let Some(found) = find_in_ndk_root(Path::new(root), host_tags, binary, &mut is_runnable)
        {
            return Some(found);
        }
    }
    if let Some(vulkan) = vulkan_sdk
        && !vulkan.is_empty()
    {
        let bin_dir = if os == "windows" { "Bin" } else { "bin" };
        let candidate = Path::new(vulkan).join(bin_dir).join(binary);
        if candidate.is_file() && is_runnable(&candidate) {
            return Some(candidate);
        }
    }
    find_in_sdk_roots(sdk_roots, host_tags, binary, &mut is_runnable)
}

// The binary in the newest NDK of the first SDK root that holds it.
fn find_in_sdk_roots(
    sdk_roots: &[Option<&str>],
    host_tags: &[&str],
    binary: &str,
    is_runnable: &mut impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    for sdk in sdk_roots.iter().flatten() {
        if sdk.is_empty() {
            continue;
        }
        let ndk_parent = Path::new(sdk).join("ndk");
        let Ok(entries) = fs::read_dir(&ndk_parent) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.is_dir())
            .collect();
        // Prefer the newest installed NDK version deterministically.
        versions.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for ndk in versions {
            if let Some(found) = find_in_ndk_root(&ndk, host_tags, binary, is_runnable) {
                return Some(found);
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
    let key = shader.file_key(&format!("spv13:{opt_tag}"));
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
    let packed_path = spv_path.with_extension("words");
    if !packed_path.exists() {
        fs::write(&packed_path, PrecompiledWords::pack(&final_bytes))
            .map_err(|err| format!("write `{}` failed: {err}", packed_path.display()))?;
    }
    Ok(SpirvEntry {
        path: spv_path,
        packed_path,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpirvOptPolicy {
    Available,
    Warn,
    Fail,
}

// `SPIRV_OPT=none` builds unoptimized SPIR-V, release builds included.
const SPIRV_OPT_NONE: &str = "none";

#[derive(Clone, Copy)]
struct SpirvOptPolicyInputs<'a> {
    profile: Option<&'a str>,
    allow_unoptimized: bool,
    tool_found: bool,
}

fn evaluate_spirv_opt_policy(inputs: SpirvOptPolicyInputs<'_>) -> SpirvOptPolicy {
    if inputs.tool_found {
        return SpirvOptPolicy::Available;
    }
    if inputs.allow_unoptimized {
        return SpirvOptPolicy::Warn;
    }
    if inputs.profile == Some("release") {
        SpirvOptPolicy::Fail
    } else {
        SpirvOptPolicy::Warn
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "build-script crate reads Cargo PROFILE and shader policy environment variables"
)]
#[expect(
    clippy::print_stdout,
    reason = "Cargo reads build-script directives from stdout"
)]
pub(crate) fn check_spirv_opt_policy(target: crate::PrecompileTarget) -> Result<(), String> {
    if target != crate::PrecompileTarget::VulkanSpirV {
        return Ok(());
    }
    for var in [
        "SPIRV_OPT",
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
        "ANDROID_NDK",
        "ANDROID_HOME",
        "ANDROID_SDK_ROOT",
        "VULKAN_SDK",
    ] {
        println!("cargo::rerun-if-env-changed={var}");
    }
    let profile = std::env::var("PROFILE").ok();
    let allow_unoptimized = std::env::var("SPIRV_OPT").is_ok_and(|value| value == SPIRV_OPT_NONE);
    match evaluate_spirv_opt_policy(SpirvOptPolicyInputs {
        profile: profile.as_deref(),
        allow_unoptimized,
        tool_found: find_spirv_opt().is_some(),
    }) {
        SpirvOptPolicy::Available => Ok(()),
        SpirvOptPolicy::Warn => {
            println!(
                "cargo::warning=emitting unoptimized SPIR-V: SPIRV_OPT=none, or no spirv-opt in SPIRV_OPT, PATH, ANDROID_NDK_HOME/ROOT, VULKAN_SDK or ANDROID_HOME/ndk"
            );
            Ok(())
        }
        SpirvOptPolicy::Fail => Err(
            "release SPIR-V builds need spirv-opt and found none in SPIRV_OPT, PATH, ANDROID_NDK_HOME/ROOT, VULKAN_SDK or ANDROID_HOME/ndk: install spirv-tools, the Vulkan SDK or the Android NDK, or set SPIRV_OPT=none to build unoptimized SPIR-V"
                .to_string(),
        ),
    }
}
