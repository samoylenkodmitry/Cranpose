// Pluggable external build-time shader precompilation target.

use std::{borrow::Cow, fs, path::Path};

use cranpose_ui_graphics::{PrecompiledStage, PrecompiledStageKey, PrecompiledStagePayload};

use crate::{
    CompiledBundle, CompiledStageKind, ModulePrecompileReport, PrecompileReport, PrecompileTarget,
    analyze::{AnalyzedShader, fnv1a_bytes},
    bundle_emit::{
        GeneratedEntry, PrecompiledExpr, emit_empty_rs, emit_lookup_fns, emit_no_archive_consts,
        generated_entry,
    },
    compiled_bundle_from_variants, module_emit,
};

/// Validated, specialized WGSL runtime shader handed to an external offline
/// compiler callback.
pub struct ExternalShaderInput<'a> {
    /// Logical shader name registered on [`crate::RuntimeShaderBundle`].
    pub name: &'a str,
    /// Stable hash of the original WGSL source text.
    pub source_hash: u64,
    /// Stable hash of the canonicalized override constants (`0` when unspecialized).
    pub overrides_hash: u64,
    /// Override-specialized and folded Naga IR module.
    pub module: &'a naga::Module,
    /// Validated Naga module analysis corresponding to [`Self::module`].
    pub info: &'a naga::valid::ModuleInfo,
    /// Whether the fragment entry point is independent of `@builtin(position)`.
    pub position_independent: bool,
    /// Whether the shader queries `textureDimensions` of its input texture.
    pub sizes_input: bool,
}

/// Bytecode or source returned by an external offline shader compiler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalShaderOutput {
    /// Little-endian 4-byte-aligned binary payload forwarded through
    /// `wgpu::ShaderModuleDescriptorPassthrough::spirv` (for SPIR-V or
    /// driver-defined binary shader containers).
    BinaryWords {
        /// Vertex entry-point symbol inside the payload.
        vertex_entry: String,
        /// Fragment entry-point symbol inside the payload.
        fragment_entry: String,
        /// Non-empty 4-byte-aligned little-endian payload bytes.
        bytes: Vec<u8>,
    },
    /// Transformed WGSL forwarded through
    /// `wgpu::ShaderModuleDescriptorPassthrough::wgsl`.
    FoldedWgsl {
        /// Vertex entry-point symbol inside the WGSL text.
        vertex_entry: String,
        /// Fragment entry-point symbol inside the WGSL text.
        fragment_entry: String,
        /// Non-empty WGSL source text.
        source: String,
    },
}

fn validate_output(name: &str, output: &ExternalShaderOutput) -> Result<u64, String> {
    match output {
        ExternalShaderOutput::BinaryWords { bytes, .. } => {
            if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
                return Err(format!(
                    "external shader `{name}` produced invalid BinaryWords length {} (must be non-empty and 4-byte aligned)",
                    bytes.len()
                ));
            }
            Ok(fnv1a_bytes(bytes))
        }
        ExternalShaderOutput::FoldedWgsl { source, .. } => {
            if source.is_empty() {
                return Err(format!(
                    "external shader `{name}` produced empty FoldedWgsl source"
                ));
            }
            Ok(fnv1a_bytes(source.as_bytes()))
        }
    }
}

fn as_input(shader: &AnalyzedShader) -> ExternalShaderInput<'_> {
    ExternalShaderInput {
        name: &shader.name,
        source_hash: shader.source_hash,
        overrides_hash: shader.overrides_hash,
        module: &shader.module,
        info: &shader.info,
        position_independent: shader.position_independent,
        sizes_input: shader.sizes_input,
    }
}

pub(crate) fn compile_in_memory(
    analyzed: &[AnalyzedShader],
    compile: &mut dyn FnMut(&ExternalShaderInput<'_>) -> Result<ExternalShaderOutput, String>,
) -> Result<CompiledBundle, String> {
    let mut variants = Vec::with_capacity(analyzed.len());
    for shader in analyzed {
        let output = compile(&as_input(shader))?;
        let library_hash = validate_output(&shader.name, &output)?;
        let precompiled = match output {
            ExternalShaderOutput::BinaryWords {
                vertex_entry,
                fragment_entry,
                bytes,
            } => cranpose_ui_graphics::PrecompiledShader {
                vertex_entry: Cow::Owned(vertex_entry),
                fragment_entry: Cow::Owned(fragment_entry),
                metallib: None,
                spirv: Some(Cow::Owned(bytes)),
                wgsl: None,
                library_hash,
                metal_binary_archive: false,
                position_independent: shader.position_independent,
                sizes_input: shader.sizes_input,
            },
            ExternalShaderOutput::FoldedWgsl {
                vertex_entry,
                fragment_entry,
                source,
            } => cranpose_ui_graphics::PrecompiledShader {
                vertex_entry: Cow::Owned(vertex_entry),
                fragment_entry: Cow::Owned(fragment_entry),
                metallib: None,
                spirv: None,
                wgsl: Some(Cow::Owned(source)),
                library_hash,
                metal_binary_archive: false,
                position_independent: shader.position_independent,
                sizes_input: shader.sizes_input,
            },
        };
        variants.push((
            shader.name.clone(),
            shader.source_hash,
            shader.overrides_hash,
            precompiled,
        ));
    }
    Ok(compiled_bundle_from_variants(variants, None, Vec::new()))
}

pub(crate) fn build_into(
    bundle_name: &str,
    out_dir: &Path,
    analyzed: &[AnalyzedShader],
    compile: &mut dyn FnMut(&ExternalShaderInput<'_>) -> Result<ExternalShaderOutput, String>,
) -> Result<PrecompileReport, String> {
    fs::create_dir_all(out_dir)
        .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
    let generated_rs = out_dir.join(format!("{bundle_name}.rs"));
    let code = if analyzed.is_empty() {
        emit_empty_rs()
    } else {
        let mut out = String::new();
        emit_no_archive_consts(&mut out);
        let mut entries: Vec<GeneratedEntry> = Vec::with_capacity(analyzed.len());
        for (idx, shader) in analyzed.iter().enumerate() {
            let output = compile(&as_input(shader))?;
            let library_hash = validate_output(&shader.name, &output)?;
            match &output {
                ExternalShaderOutput::BinaryWords {
                    vertex_entry,
                    fragment_entry,
                    bytes,
                } => {
                    let artifact = out_dir.join(format!("{bundle_name}_{idx}.bin"));
                    fs::write(&artifact, bytes)
                        .map_err(|err| format!("write `{}` failed: {err}", artifact.display()))?;
                    let const_name = format!("EXT_BIN_{idx}");
                    out.push_str(&format!(
                        "const {const_name}: &[u8] = include_bytes!({:?});\n",
                        artifact.to_string_lossy()
                    ));
                    let spirv_expr = format!("Some(std::borrow::Cow::Borrowed({const_name}))");
                    entries.push(generated_entry(
                        shader,
                        &PrecompiledExpr {
                            vertex_entry,
                            fragment_entry,
                            metallib: "None",
                            spirv: &spirv_expr,
                            wgsl: "None",
                            library_hash,
                            metal_binary_archive: false,
                        },
                    ));
                }
                ExternalShaderOutput::FoldedWgsl {
                    vertex_entry,
                    fragment_entry,
                    source,
                } => {
                    let artifact = out_dir.join(format!("{bundle_name}_{idx}.wgsl"));
                    fs::write(&artifact, source)
                        .map_err(|err| format!("write `{}` failed: {err}", artifact.display()))?;
                    let const_name = format!("EXT_WGSL_{idx}");
                    out.push_str(&format!(
                        "const {const_name}: &str = include_str!({:?});\n",
                        artifact.to_string_lossy()
                    ));
                    let wgsl_expr = format!("Some(std::borrow::Cow::Borrowed({const_name}))");
                    entries.push(generated_entry(
                        shader,
                        &PrecompiledExpr {
                            vertex_entry,
                            fragment_entry,
                            metallib: "None",
                            spirv: "None",
                            wgsl: &wgsl_expr,
                            library_hash,
                            metal_binary_archive: false,
                        },
                    ));
                }
            }
        }
        emit_lookup_fns(&mut out, &entries);
        out
    };
    fs::write(&generated_rs, code)
        .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
    Ok(PrecompileReport {
        generated_rs,
        target: PrecompileTarget::External,
        shader_count: analyzed.len(),
        binary_archive: None,
        binary_archive_archs: Vec::new(),
    })
}

/// Compiler and target identity stamped onto every [`PrecompiledStageKey`]
/// emitted by an external offline compiler.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExternalStageTarget {
    /// Offline compiler identifier (for example `"crnp-v1"`).
    pub compiler_id: String,
    /// Target architecture or backend identifier (for example `"nv-sm89"`).
    pub target: String,
}

impl ExternalStageTarget {
    /// Constructs a new external compiler/target identity pair.
    pub fn new(compiler_id: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            compiler_id: compiler_id.into(),
            target: target.into(),
        }
    }
}

/// Validated, specialized WGSL stage handed to an external offline compiler for
/// a [`crate::ShaderModuleBundle`].
pub struct ExternalStageInput<'a> {
    /// Logical module name registered on [`crate::ShaderModuleBundle`].
    pub name: &'a str,
    /// Pipeline stage kind of [`Self::key`]'s `entry`.
    pub stage: CompiledStageKind,
    /// Unified stage key `(source_hash, overrides_hash, entry, compiler_id, target)`.
    pub key: PrecompiledStageKey,
    /// Override-specialized, folded, and compacted Naga IR module.
    pub module: &'a naga::Module,
    /// Validated Naga module analysis corresponding to [`Self::module`].
    pub info: &'a naga::valid::ModuleInfo,
}

/// Precompiled bytecode or folded WGSL returned for one entry point by an
/// external offline compiler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalStageOutput {
    /// Little-endian 4-byte-aligned binary words forwarded through
    /// `wgpu::ShaderModuleDescriptorPassthrough::spirv`.
    BinaryWords {
        /// Entry-point symbol inside the compiled binary payload.
        compiled_entry: String,
        /// Non-empty 4-byte-aligned little-endian payload bytes.
        bytes: Vec<u8>,
    },
    /// Transformed WGSL forwarded through
    /// `wgpu::ShaderModuleDescriptorPassthrough::wgsl`.
    FoldedWgsl {
        /// Entry-point symbol inside the transformed WGSL source.
        compiled_entry: String,
        /// Non-empty WGSL source text.
        source: String,
    },
}

fn validate_stage_target(target: &ExternalStageTarget) -> Result<(), String> {
    if target.compiler_id.trim().is_empty() {
        return Err("external stage target `compiler_id` must be non-empty".to_owned());
    }
    if target.target.trim().is_empty() {
        return Err("external stage target `target` must be non-empty".to_owned());
    }
    Ok(())
}

fn stage_from_external_output(
    name: &str,
    entry: &str,
    output: ExternalStageOutput,
) -> Result<PrecompiledStage, String> {
    match output {
        ExternalStageOutput::BinaryWords {
            compiled_entry,
            bytes,
        } => {
            if compiled_entry.is_empty() {
                return Err(format!(
                    "external shader `{name}` entry `{entry}` produced an empty compiled_entry"
                ));
            }
            if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
                return Err(format!(
                    "external shader `{name}` entry `{entry}` produced invalid BinaryWords length {} (must be non-empty and 4-byte aligned)",
                    bytes.len()
                ));
            }
            let library_hash = fnv1a_bytes(&bytes);
            Ok(PrecompiledStage {
                compiled_entry: Cow::Owned(compiled_entry),
                library_hash,
                payload: PrecompiledStagePayload::BinaryWords(Cow::Owned(bytes)),
            })
        }
        ExternalStageOutput::FoldedWgsl {
            compiled_entry,
            source,
        } => {
            if compiled_entry.is_empty() {
                return Err(format!(
                    "external shader `{name}` entry `{entry}` produced an empty compiled_entry"
                ));
            }
            if source.is_empty() {
                return Err(format!(
                    "external shader `{name}` entry `{entry}` produced empty FoldedWgsl source"
                ));
            }
            let library_hash = fnv1a_bytes(source.as_bytes());
            Ok(PrecompiledStage {
                compiled_entry: Cow::Owned(compiled_entry),
                library_hash,
                payload: PrecompiledStagePayload::Wgsl(Cow::Owned(source)),
            })
        }
    }
}

pub(crate) fn compile_module_stages(
    analyzed: &[AnalyzedShader],
    target: &ExternalStageTarget,
    compile: &mut dyn FnMut(&ExternalStageInput<'_>) -> Result<ExternalStageOutput, String>,
) -> Result<Vec<(PrecompiledStageKey, PrecompiledStage)>, String> {
    validate_stage_target(target)?;
    let mut stages = Vec::new();
    for shader in analyzed {
        for ep in &shader.module.entry_points {
            let stage = match ep.stage {
                naga::ShaderStage::Vertex => CompiledStageKind::Vertex,
                naga::ShaderStage::Fragment => CompiledStageKind::Fragment,
                naga::ShaderStage::Compute => CompiledStageKind::Compute,
                other => {
                    return Err(format!(
                        "`{}` uses unsupported shader stage {other:?}",
                        shader.name
                    ));
                }
            };
            let key = PrecompiledStageKey::new(
                shader.source_hash,
                shader.overrides_hash,
                ep.name.clone(),
                target.compiler_id.clone(),
                target.target.clone(),
            );
            let input = ExternalStageInput {
                name: &shader.name,
                stage,
                key: key.clone(),
                module: &shader.module,
                info: &shader.info,
            };
            let output = compile(&input)?;
            let compiled = stage_from_external_output(&shader.name, &ep.name, output)?;
            stages.push((key, compiled));
        }
    }
    Ok(stages)
}

pub(crate) fn build_module_stages_into(
    bundle_name: &str,
    out_dir: &Path,
    analyzed: &[AnalyzedShader],
    target: &ExternalStageTarget,
    compile: &mut dyn FnMut(&ExternalStageInput<'_>) -> Result<ExternalStageOutput, String>,
) -> Result<ModulePrecompileReport, String> {
    fs::create_dir_all(out_dir)
        .map_err(|err| format!("create `{}` failed: {err}", out_dir.display()))?;
    let stages = compile_module_stages(analyzed, target, compile)?;
    let (code, stage_count) = module_emit::emit_external_stages_rs(bundle_name, out_dir, &stages)?;
    let generated_rs = out_dir.join(format!("{bundle_name}.rs"));
    fs::write(&generated_rs, code)
        .map_err(|err| format!("write `{}` failed: {err}", generated_rs.display()))?;
    Ok(ModulePrecompileReport {
        generated_rs,
        target: PrecompileTarget::External,
        module_count: analyzed.len(),
        stage_count,
    })
}
