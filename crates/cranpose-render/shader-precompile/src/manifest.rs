// Build-time `CRANPOSE_SHADER_MANIFEST` JSON loader, captured pipeline-record
// decoder (`CPF3`/`CPV1` + `RSP5`), and combined bundle builder for runtime and
// general WGSL modules.

use std::{
    fs,
    path::{Path, PathBuf},
};

use cranpose_ui_graphics::{
    BUILTIN_RUNTIME_SHADER_SOURCES, FxHashMap, FxHashSet, RUNTIME_SHADER_PRELUDE_WGSL,
    framework_shaders, runtime_shader_source_hash,
};

use crate::{
    MetalPipelineDescriptor, ModulePrecompileReport, PrecompileReport, PrecompileTarget,
    RuntimeShaderBundle, ShaderModuleBundle,
    analyze::{analyze_runtime_shader, canonicalize_overrides},
};

/// Schema version accepted by [`load_shader_manifest`].
pub const SHADER_MANIFEST_VERSION: u32 = 1;

const FIRST_SCREEN_MAGIC: &[u8; 4] = b"CPF3";
const VISITED_MAGIC: &[u8; 4] = b"CPV1";
const RECORDS_SECTION_MAGIC: &[u8; 4] = b"RSP5";

/// One WGSL module entry inside a [`ShaderManifest`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ShaderManifestModule {
    /// 64-bit FNV-1a hash matching `cranpose_ui_graphics::runtime_shader_source_hash`.
    pub source_hash: u64,
    /// Stripped UTF-8 WGSL source text.
    pub source: String,
}

/// Build-time shader manifest emitted by `cranpose-build` (combining the
/// static `cranpose_wgsl` inventory with optional captured pipeline records).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct ShaderManifest {
    /// Schema version (must match [`SHADER_MANIFEST_VERSION`]).
    pub version: u32,
    /// Deduplicated WGSL modules extracted from application and dependency crates.
    #[serde(default)]
    pub modules: Vec<ShaderManifestModule>,
    /// Optional binary file holding captured `CPF3`/`CPV1` pipeline records.
    #[serde(default)]
    pub pipeline_records: Option<PathBuf>,
    /// Optional explicit Apple Metal pipeline descriptors for `metal-tt`.
    #[serde(default)]
    pub metal_pipeline_descriptors: Vec<MetalPipelineDescriptor>,
}

/// One captured runtime shader pipeline override set decoded from
/// `first-screen-pipelines.bin` / visited pipeline records.
#[derive(Clone, Debug, PartialEq)]
pub struct CapturedShaderVariant {
    /// 64-bit FNV-1a hash of the shader's WGSL source text.
    pub source_hash: u64,
    /// 64-bit hash of the canonicalized pipeline override constants (`0` when empty).
    pub overrides_hash: u64,
    /// Canonicalized `(override_name, value)` pairs captured at draw time.
    pub constants: Vec<(String, f64)>,
}

/// Configuration controlling how [`prepare_manifest_bundles`] and
/// [`build_manifest_into`] compile a [`ShaderManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestBundleConfig {
    /// Target shader bytecode format (`PrecompileTarget::Auto` detects from Cargo env).
    pub target: PrecompileTarget,
    /// When `true`, fail if any captured shader record cannot be resolved to a
    /// known manifest or framework WGSL source.
    pub strict: bool,
    /// Apple GPU architectures compiled into an offline `metal-tt` binary archive.
    pub apple_gpu_archs: Vec<String>,
    /// Optional directory where `<runtime_bundle_name>.binary.metallib` is staged.
    pub binary_archive_out_dir: Option<PathBuf>,
}

impl Default for ManifestBundleConfig {
    fn default() -> Self {
        Self {
            target: PrecompileTarget::Auto,
            strict: false,
            apple_gpu_archs: Vec::new(),
            binary_archive_out_dir: None,
        }
    }
}

/// Prepared runtime and general module bundles ready for either in-memory
/// compilation or `$OUT_DIR` code generation.
pub struct PreparedManifestBundles {
    /// Runtime shader bundle holding manifest runtime shaders and captured override variants.
    pub runtime_bundle: RuntimeShaderBundle,
    /// General WGSL module bundle holding non-runtime shaders with arbitrary entry points.
    pub module_bundle: ShaderModuleBundle,
    /// Number of runtime shader entries queued for compilation (including captured variants).
    pub runtime_variants: usize,
    /// Number of general WGSL modules queued for compilation.
    pub fixed_modules: usize,
    /// Number of captured pipeline-record variants resolved and queued.
    pub captured_variants: usize,
    /// Number of helper or material snippets skipped because they declare no entry points.
    pub skipped_snippets: usize,
    /// Captured `source_hash` values absent from both the manifest and framework sources.
    pub unresolved_captured: Vec<u64>,
}

/// Summary returned by [`build_manifest`] and [`build_manifest_into`].
#[derive(Clone, Debug)]
pub struct ManifestPrecompileReport {
    /// Report for the generated runtime shader bundle.
    pub runtime_report: PrecompileReport,
    /// Report for the generated general WGSL module bundle.
    pub module_report: ModulePrecompileReport,
    /// Number of runtime shader variants compiled.
    pub runtime_variants: usize,
    /// Number of general WGSL modules compiled.
    pub fixed_modules: usize,
    /// Number of captured override variants compiled.
    pub captured_variants: usize,
    /// Number of entry-point-less helper or material snippets skipped.
    pub skipped_snippets: usize,
    /// Captured `source_hash` values absent from both the manifest and framework sources.
    pub unresolved_captured: Vec<u64>,
}

/// Loads and validates a `CRANPOSE_SHADER_MANIFEST` JSON file from `path`.
pub fn load_shader_manifest(path: &Path) -> Result<ShaderManifest, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("read shader manifest `{}` failed: {err}", path.display()))?;
    let mut manifest: ShaderManifest = serde_json::from_str(&raw)
        .map_err(|err| format!("parse shader manifest `{}` failed: {err}", path.display()))?;
    if manifest.version != SHADER_MANIFEST_VERSION {
        return Err(format!(
            "unsupported shader manifest version {} in `{}` (expected {})",
            manifest.version,
            path.display(),
            SHADER_MANIFEST_VERSION
        ));
    }
    for (index, module) in manifest.modules.iter().enumerate() {
        let actual = runtime_shader_source_hash(&module.source);
        if module.source_hash != actual {
            return Err(format!(
                "shader manifest `{}` module[{index}] source_hash 0x{:016x} does not match WGSL content 0x{actual:016x}",
                path.display(),
                module.source_hash
            ));
        }
    }
    if let Some(records) = manifest.pipeline_records.as_mut()
        && records.is_relative()
        && let Some(parent) = path.parent()
    {
        *records = parent.join(&*records);
    }
    Ok(manifest)
}

/// Parses captured runtime shader override records from concatenated `CPF3`
/// (first-screen) and `CPV1` (visited-screen) binary pipeline-record sections.
pub fn parse_captured_shader_records(bytes: &[u8]) -> Result<Vec<CapturedShaderVariant>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut cursor = bytes;
    let mut seen = FxHashSet::default();
    let mut variants = Vec::new();
    while !cursor.is_empty() {
        let rest = if let Some(after) = cursor.strip_prefix(FIRST_SCREEN_MAGIC.as_slice()) {
            // Skip 8-byte key layout + 1-byte backend + 4-byte width + 4-byte height.
            after
                .get(17..)
                .ok_or_else(|| "truncated CPF3 pipeline records header".to_owned())?
        } else if let Some(after) = cursor.strip_prefix(VISITED_MAGIC.as_slice()) {
            // Skip 8-byte key layout + 1-byte backend.
            after
                .get(9..)
                .ok_or_else(|| "truncated CPV1 pipeline records header".to_owned())?
        } else {
            return Err(format!(
                "unrecognized pipeline records section header at byte offset {}",
                bytes.len() - cursor.len()
            ));
        };
        let (section_variants, next) = decode_rsp5_shaders(rest)?;
        for variant in section_variants {
            if seen.insert((variant.source_hash, variant.overrides_hash)) {
                variants.push(variant);
            }
        }
        cursor = next;
    }
    Ok(variants)
}

/// Classifies every module in `manifest`, merges any captured runtime-shader
/// override variants from `manifest.pipeline_records`, and builds ready-to-compile
/// [`RuntimeShaderBundle`] and [`ShaderModuleBundle`] instances.
pub fn prepare_manifest_bundles(
    manifest: &ShaderManifest,
    runtime_bundle_name: &str,
    fixed_bundle_name: &str,
    config: &ManifestBundleConfig,
) -> Result<PreparedManifestBundles, String> {
    let descriptors = if manifest.metal_pipeline_descriptors.is_empty() {
        MetalPipelineDescriptor::cranpose_composition_targets()
    } else {
        manifest.metal_pipeline_descriptors.clone()
    };
    let arch_refs: Vec<&str> = config.apple_gpu_archs.iter().map(String::as_str).collect();
    let mut runtime_bundle = RuntimeShaderBundle::new(runtime_bundle_name)
        .with_target(config.target)
        .with_apple_gpu_archs(&arch_refs)
        .with_metal_pipeline_descriptors(&descriptors);
    if let Some(dir) = &config.binary_archive_out_dir {
        runtime_bundle = runtime_bundle.with_binary_archive_out_dir(dir);
    }
    let mut module_bundle = ShaderModuleBundle::new(fixed_bundle_name).with_target(config.target);

    let mut state = BundleCollector::new();
    state.queue_manifest_modules(&manifest.modules, &mut runtime_bundle, &mut module_bundle)?;
    if let Some(records_path) = &manifest.pipeline_records {
        state.queue_captured_records(records_path, config.strict, &mut runtime_bundle)?;
    }

    Ok(PreparedManifestBundles {
        runtime_bundle,
        module_bundle,
        runtime_variants: state.runtime_variants,
        fixed_modules: state.fixed_modules,
        captured_variants: state.captured_variants,
        skipped_snippets: state.skipped_snippets,
        unresolved_captured: state.unresolved_captured,
    })
}

struct BundleCollector {
    framework_fixed_hashes: FxHashSet<u64>,
    framework_runtime_hashes: FxHashSet<u64>,
    runtime_sources: FxHashMap<u64, String>,
    queued_runtime: FxHashSet<(u64, u64)>,
    queued_fixed: FxHashSet<u64>,
    runtime_variants: usize,
    fixed_modules: usize,
    captured_variants: usize,
    skipped_snippets: usize,
    unresolved_captured: Vec<u64>,
}

impl BundleCollector {
    fn new() -> Self {
        let framework_fixed_hashes: FxHashSet<u64> = framework_shaders::MODULES
            .iter()
            .chain(&framework_shaders::MODULES_WITHOUT_WEBGL)
            .map(|(_, wgsl)| runtime_shader_source_hash(wgsl))
            .collect();
        let mut runtime_sources: FxHashMap<u64, String> = FxHashMap::default();
        for wgsl in BUILTIN_RUNTIME_SHADER_SOURCES
            .into_iter()
            .chain([framework_shaders::GPU_TEXT_BRUSH_EFFECT_WGSL])
        {
            runtime_sources.insert(runtime_shader_source_hash(wgsl), wgsl.to_owned());
        }
        let framework_runtime_hashes: FxHashSet<u64> = runtime_sources.keys().copied().collect();
        Self {
            framework_fixed_hashes,
            framework_runtime_hashes,
            runtime_sources,
            queued_runtime: FxHashSet::default(),
            queued_fixed: FxHashSet::default(),
            runtime_variants: 0,
            fixed_modules: 0,
            captured_variants: 0,
            skipped_snippets: 0,
            unresolved_captured: Vec::new(),
        }
    }

    fn queue_manifest_modules(
        &mut self,
        modules: &[ShaderManifestModule],
        runtime_bundle: &mut RuntimeShaderBundle,
        module_bundle: &mut ShaderModuleBundle,
    ) -> Result<(), String> {
        for (index, entry) in modules.iter().enumerate() {
            let name = format!("manifest_{index}_{:016x}", entry.source_hash);
            match classify_manifest_module(&name, &entry.source)? {
                ClassifiedModule::Runtime(wgsl) => {
                    let hash = runtime_shader_source_hash(&wgsl);
                    self.runtime_sources
                        .entry(hash)
                        .or_insert_with(|| wgsl.clone());
                    if !self.framework_runtime_hashes.contains(&hash)
                        && self.queued_runtime.insert((hash, 0))
                    {
                        runtime_bundle.add(name, wgsl);
                        self.runtime_variants += 1;
                    }
                }
                ClassifiedModule::PreludeRuntime {
                    direct,
                    with_newline,
                } => {
                    let direct_hash = runtime_shader_source_hash(&direct);
                    self.runtime_sources
                        .entry(direct_hash)
                        .or_insert_with(|| direct.clone());
                    let newline_hash = runtime_shader_source_hash(&with_newline);
                    self.runtime_sources
                        .entry(newline_hash)
                        .or_insert_with(|| with_newline);
                    if !self.framework_runtime_hashes.contains(&direct_hash)
                        && self.queued_runtime.insert((direct_hash, 0))
                    {
                        runtime_bundle.add(name, direct);
                        self.runtime_variants += 1;
                    }
                }
                ClassifiedModule::Fixed => {
                    if !self.framework_fixed_hashes.contains(&entry.source_hash)
                        && self.queued_fixed.insert(entry.source_hash)
                    {
                        module_bundle.add(name, &entry.source);
                        self.fixed_modules += 1;
                    }
                }
                ClassifiedModule::Snippet => {
                    self.skipped_snippets += 1;
                }
            }
        }
        Ok(())
    }

    fn queue_captured_records(
        &mut self,
        records_path: &Path,
        strict: bool,
        runtime_bundle: &mut RuntimeShaderBundle,
    ) -> Result<(), String> {
        let bytes = fs::read(records_path).map_err(|err| {
            format!(
                "read captured pipeline records `{}` failed: {err}",
                records_path.display()
            )
        })?;
        let captured = parse_captured_shader_records(&bytes).map_err(|err| {
            format!(
                "parse captured pipeline records `{}` failed: {err}",
                records_path.display()
            )
        })?;
        for (index, variant) in captured.into_iter().enumerate() {
            let Some(wgsl) = self.runtime_sources.get(&variant.source_hash) else {
                if !self.unresolved_captured.contains(&variant.source_hash) {
                    self.unresolved_captured.push(variant.source_hash);
                }
                continue;
            };
            let const_refs: Vec<(&str, f64)> = variant
                .constants
                .iter()
                .map(|(k, v)| (k.as_str(), *v))
                .collect();
            let (_, overrides_hash) = canonicalize_overrides(&const_refs);
            if !self
                .queued_runtime
                .insert((variant.source_hash, overrides_hash))
            {
                continue;
            }
            let name = format!(
                "captured_{index}_{:016x}_{overrides_hash:016x}",
                variant.source_hash
            );
            if let Err(err) = analyze_runtime_shader(&name, wgsl, &const_refs) {
                if strict {
                    return Err(format!(
                        "strict shader precompilation failed for captured variant: {err}"
                    ));
                }
                if !self.unresolved_captured.contains(&variant.source_hash) {
                    self.unresolved_captured.push(variant.source_hash);
                }
                continue;
            }
            runtime_bundle.add_specialized(name, wgsl, &const_refs);
            self.runtime_variants += 1;
            self.captured_variants += 1;
        }
        if strict && !self.unresolved_captured.is_empty() {
            let hashes: Vec<String> = self
                .unresolved_captured
                .iter()
                .map(|hash| format!("0x{hash:016x}"))
                .collect();
            return Err(format!(
                "strict shader precompilation failed: captured pipeline records reference unknown shader source hash(es) [{}]",
                hashes.join(", ")
            ));
        }
        Ok(())
    }
}

/// Precompiles `manifest` into `<out_dir>/<runtime_bundle_name>.rs` and
/// `<out_dir>/<fixed_bundle_name>.rs`.
pub fn build_manifest_into(
    manifest: &ShaderManifest,
    runtime_bundle_name: &str,
    fixed_bundle_name: &str,
    out_dir: &Path,
    config: &ManifestBundleConfig,
) -> Result<ManifestPrecompileReport, String> {
    let prepared =
        prepare_manifest_bundles(manifest, runtime_bundle_name, fixed_bundle_name, config)?;
    let runtime_report = prepared.runtime_bundle.build_into(out_dir)?;
    let module_report = prepared.module_bundle.build_into(out_dir)?;
    Ok(ManifestPrecompileReport {
        runtime_report,
        module_report,
        runtime_variants: prepared.runtime_variants,
        fixed_modules: prepared.fixed_modules,
        captured_variants: prepared.captured_variants,
        skipped_snippets: prepared.skipped_snippets,
        unresolved_captured: prepared.unresolved_captured,
    })
}

/// Precompiles `manifest` into Cargo's `$OUT_DIR/<runtime_bundle_name>.rs` and
/// `$OUT_DIR/<fixed_bundle_name>.rs`.
pub fn build_manifest(
    manifest: &ShaderManifest,
    runtime_bundle_name: &str,
    fixed_bundle_name: &str,
    config: &ManifestBundleConfig,
) -> Result<ManifestPrecompileReport, String> {
    let prepared =
        prepare_manifest_bundles(manifest, runtime_bundle_name, fixed_bundle_name, config)?;
    let runtime_report = prepared.runtime_bundle.build()?;
    let module_report = prepared.module_bundle.build()?;
    Ok(ManifestPrecompileReport {
        runtime_report,
        module_report,
        runtime_variants: prepared.runtime_variants,
        fixed_modules: prepared.fixed_modules,
        captured_variants: prepared.captured_variants,
        skipped_snippets: prepared.skipped_snippets,
        unresolved_captured: prepared.unresolved_captured,
    })
}

enum ClassifiedModule {
    Runtime(String),
    PreludeRuntime {
        direct: String,
        with_newline: String,
    },
    Fixed,
    Snippet,
}

fn declares_entry_point(source: &str) -> bool {
    source.contains("@vertex") || source.contains("@fragment") || source.contains("@compute")
}

fn classify_manifest_module(name: &str, source: &str) -> Result<ClassifiedModule, String> {
    if analyze_runtime_shader(name, source, &[]).is_ok() {
        return Ok(ClassifiedModule::Runtime(source.to_owned()));
    }
    if source.contains("@fragment")
        && source.contains("effect_fs")
        && !source.contains("fullscreen_vs")
    {
        let direct = format!("{RUNTIME_SHADER_PRELUDE_WGSL}{source}");
        if analyze_runtime_shader(name, &direct, &[]).is_ok() {
            let with_newline = format!("{RUNTIME_SHADER_PRELUDE_WGSL}\n{source}");
            return Ok(ClassifiedModule::PreludeRuntime {
                direct,
                with_newline,
            });
        }
    }
    match naga::front::wgsl::parse_str(source) {
        Ok(module) => {
            if module.entry_points.is_empty() {
                Ok(ClassifiedModule::Snippet)
            } else {
                Ok(ClassifiedModule::Fixed)
            }
        }
        Err(err) => {
            if declares_entry_point(source) {
                Err(format!(
                    "manifest shader `{name}` declares an entry point but failed WGSL compilation: {err}"
                ))
            } else {
                // Partial WGSL helper or material snippet (for example a `ShadedSurface`
                // body referencing host template helpers) with no shader entry points.
                Ok(ClassifiedModule::Snippet)
            }
        }
    }
}

fn read_chunk<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk::<N>()?;
    *bytes = rest;
    Some(*head)
}

fn read_name(bytes: &mut &[u8]) -> Option<String> {
    let [len] = read_chunk(bytes)?;
    let (name_bytes, rest) = bytes.split_at_checked(usize::from(len))?;
    *bytes = rest;
    String::from_utf8(name_bytes.to_vec()).ok()
}

fn skip_marked_entries(
    bytes: &mut &[u8],
    mut skip_entry: impl FnMut(&mut &[u8]) -> Option<()>,
) -> Option<()> {
    let count = u32::from_le_bytes(read_chunk(bytes)?);
    for _ in 0..count {
        skip_entry(bytes)?;
        let [_mark] = read_chunk(bytes)?;
    }
    Some(())
}

fn decode_rsp5_shader_entry(bytes: &mut &[u8]) -> Result<CapturedShaderVariant, String> {
    let source_hash = u64::from_le_bytes(
        read_chunk(bytes)
            .ok_or_else(|| "truncated shader source_hash in RSP5 pipeline records".to_owned())?,
    );
    let overrides_hash =
        u64::from_le_bytes(read_chunk(bytes).ok_or_else(|| {
            "truncated shader overrides_hash in RSP5 pipeline records".to_owned()
        })?);
    let const_count =
        u16::from_le_bytes(read_chunk(bytes).ok_or_else(|| {
            "truncated shader constant count in RSP5 pipeline records".to_owned()
        })?);
    let mut constants = Vec::with_capacity(usize::from(const_count));
    for _ in 0..const_count {
        let name = read_name(bytes)
            .ok_or_else(|| "truncated shader constant name in RSP5 pipeline records".to_owned())?;
        let raw_value = read_chunk(bytes)
            .ok_or_else(|| "truncated shader constant value in RSP5 pipeline records".to_owned())?;
        constants.push((name, f64::from_le_bytes(raw_value)));
    }
    let [_mark] = read_chunk(bytes)
        .ok_or_else(|| "truncated shader record mark in RSP5 pipeline records".to_owned())?;
    let const_refs: Vec<(&str, f64)> = constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let (canonical, computed_overrides_hash) = canonicalize_overrides(&const_refs);
    let effective_overrides = if constants.is_empty() {
        overrides_hash
    } else {
        computed_overrides_hash
    };
    Ok(CapturedShaderVariant {
        source_hash,
        overrides_hash: effective_overrides,
        constants: canonical,
    })
}

fn decode_rsp5_shaders(bytes: &[u8]) -> Result<(Vec<CapturedShaderVariant>, &[u8]), String> {
    let mut cursor = bytes
        .strip_prefix(RECORDS_SECTION_MAGIC.as_slice())
        .ok_or_else(|| "missing RSP5 magic inside pipeline records section".to_owned())?;
    skip_marked_entries(&mut cursor, |c| read_chunk::<8>(c).map(|_| ()))
        .ok_or_else(|| "truncated shape list in RSP5 pipeline records".to_owned())?;
    let shader_count = u32::from_le_bytes(
        read_chunk(&mut cursor)
            .ok_or_else(|| "truncated shader list count in RSP5 pipeline records".to_owned())?,
    );
    let mut variants = Vec::with_capacity(usize::try_from(shader_count).unwrap_or(0));
    for _ in 0..shader_count {
        variants.push(decode_rsp5_shader_entry(&mut cursor)?);
    }
    skip_marked_entries(&mut cursor, |c| read_name(c).map(|_| ()))
        .ok_or_else(|| "truncated fixed pipeline list in RSP5 pipeline records".to_owned())?;
    Ok((variants, cursor))
}
