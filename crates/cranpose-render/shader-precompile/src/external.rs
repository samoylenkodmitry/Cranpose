// Pluggable external build-time shader precompilation target.

use std::{borrow::Cow, fs, path::Path};

use crate::{
    CompiledBundle, GeneratedEntry, PrecompileReport, PrecompileTarget, PrecompiledExpr,
    analyze::{AnalyzedShader, fnv1a_bytes},
    compiled_bundle_from_variants, emit_empty_rs, emit_lookup_fns, emit_no_archive_consts,
    generated_entry,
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
