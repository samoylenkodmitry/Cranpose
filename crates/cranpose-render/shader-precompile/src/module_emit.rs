// Rust source code generation for `ShaderModuleBundle` precompiled stage tables.

use std::{fmt::Write as _, fs, path::Path};

use cranpose_ui_graphics::{
    PRECOMPILED_COMPILER_NAGA_MSL, PRECOMPILED_COMPILER_NAGA_SPV, PRECOMPILED_COMPILER_NAGA_WGSL,
    PRECOMPILED_TARGET_IOS_METAL, PRECOMPILED_TARGET_IOS_SIM_METAL, PRECOMPILED_TARGET_MACOS_METAL,
    PRECOMPILED_TARGET_VULKAN_SPIRV, PRECOMPILED_TARGET_WEB_WGSL, PrecompiledStage,
    PrecompiledStageKey, PrecompiledStagePayload, PrecompiledWords,
};

use crate::{
    PrecompileTarget,
    analyze::AnalyzedShader,
    bundle_emit::{packed_words, plain_words},
    metal, spirv, wgsl,
};

pub(crate) fn target_identity(target: PrecompileTarget) -> Option<(&'static str, &'static str)> {
    match target {
        PrecompileTarget::VulkanSpirV => Some((
            PRECOMPILED_COMPILER_NAGA_SPV,
            PRECOMPILED_TARGET_VULKAN_SPIRV,
        )),
        PrecompileTarget::MacOsMetal => Some((
            PRECOMPILED_COMPILER_NAGA_MSL,
            PRECOMPILED_TARGET_MACOS_METAL,
        )),
        PrecompileTarget::IosMetal => {
            Some((PRECOMPILED_COMPILER_NAGA_MSL, PRECOMPILED_TARGET_IOS_METAL))
        }
        PrecompileTarget::IosSimulatorMetal => Some((
            PRECOMPILED_COMPILER_NAGA_MSL,
            PRECOMPILED_TARGET_IOS_SIM_METAL,
        )),
        PrecompileTarget::WebWgsl => {
            Some((PRECOMPILED_COMPILER_NAGA_WGSL, PRECOMPILED_TARGET_WEB_WGSL))
        }
        PrecompileTarget::Auto | PrecompileTarget::WgslOnly | PrecompileTarget::External => None,
    }
}

struct StageRow {
    source_hash: u64,
    overrides_hash: u64,
    entry: String,
    compiler_id: String,
    target: String,
    compiled_entry: String,
    library_hash: u64,
    payload_expr: String,
}

pub(crate) fn emit_empty_stages_rs() -> String {
    "#[allow(dead_code, unreachable_pub, reason = \"generated shader stage bundle helpers\")]\n\
     pub fn precompiled_stage(\n\
     \x20   _source_hash: u64,\n\
     \x20   _overrides_hash: u64,\n\
     \x20   _entry: &str,\n\
     \x20   _compiler_id: &str,\n\
     \x20   _target: &str,\n\
     ) -> Option<cranpose_ui_graphics::PrecompiledStage> {\n\
     \x20   None\n\
     }\n\
     #[allow(dead_code, unreachable_pub, reason = \"generated shader stage bundle helpers\")]\n\
     pub fn precompiled_stages() -> Vec<(\n\
     \x20   cranpose_ui_graphics::PrecompiledStageKey,\n\
     \x20   cranpose_ui_graphics::PrecompiledStage,\n\
     )> {\n\
     \x20   Vec::new()\n\
     }\n"
    .to_owned()
}

fn emit_stage_table(out: &mut String, rows: &[StageRow]) {
    out.push_str(
        "const STAGES: &[(u64, u64, &str, &str, &str, cranpose_ui_graphics::PrecompiledStage)] = &[\n",
    );
    for row in rows {
        writeln!(
            out,
            "    (0x{:016x}u64, 0x{:016x}u64, {:?}, {:?}, {:?}, cranpose_ui_graphics::PrecompiledStage {{\n\
             \x20       compiled_entry: std::borrow::Cow::Borrowed({:?}),\n\
             \x20       library_hash: 0x{:016x}u64,\n\
             \x20       payload: {},\n\
             \x20   }}),",
            row.source_hash,
            row.overrides_hash,
            row.entry,
            row.compiler_id,
            row.target,
            row.compiled_entry,
            row.library_hash,
            row.payload_expr,
        )
        .expect("writing to String cannot fail");
    }
    out.push_str(
        "];\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader stage bundle helpers\")]\n\
         pub fn precompiled_stage(\n\
         \x20   source_hash: u64,\n\
         \x20   overrides_hash: u64,\n\
         \x20   entry: &str,\n\
         \x20   compiler_id: &str,\n\
         \x20   target: &str,\n\
         ) -> Option<cranpose_ui_graphics::PrecompiledStage> {\n\
         \x20   STAGES\n\
         \x20       .iter()\n\
         \x20       .find(|row| {\n\
         \x20           row.0 == source_hash\n\
         \x20               && row.1 == overrides_hash\n\
         \x20               && row.2 == entry\n\
         \x20               && row.3 == compiler_id\n\
         \x20               && row.4 == target\n\
         \x20       })\n\
         \x20       .map(|row| row.5.clone())\n\
         }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader stage bundle helpers\")]\n\
         pub fn precompiled_stages() -> Vec<(\n\
         \x20   cranpose_ui_graphics::PrecompiledStageKey,\n\
         \x20   cranpose_ui_graphics::PrecompiledStage,\n\
         )> {\n\
         \x20   STAGES\n\
         \x20       .iter()\n\
         \x20       .map(|row| {\n\
         \x20           (\n\
         \x20               cranpose_ui_graphics::PrecompiledStageKey::new(\n\
         \x20                   row.0,\n\
         \x20                   row.1,\n\
         \x20                   row.2,\n\
         \x20                   row.3,\n\
         \x20                   row.4,\n\
         \x20               ),\n\
         \x20               row.5.clone(),\n\
         \x20           )\n\
         \x20       })\n\
         \x20       .collect()\n\
         }\n",
    );
}

pub(crate) fn emit_metallib_stages_rs(
    target: PrecompileTarget,
    analyzed: &[AnalyzedShader],
    output: &metal::ModuleMetalOutput,
) -> (String, usize) {
    let (compiler_id, target_tag) =
        target_identity(target).expect("Apple metal target has a compiler/target identity");
    let mut out = String::new();
    writeln!(
        out,
        "const METALLIB: &[u8] = include_bytes!({:?});",
        output.path.to_string_lossy()
    )
    .expect("writing to String cannot fail");
    let mut rows = Vec::new();
    for (shader, entries) in analyzed.iter().zip(&output.entry_points) {
        for (_, wgsl_name, compiled_name) in entries {
            rows.push(StageRow {
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                entry: wgsl_name.clone(),
                compiler_id: compiler_id.to_owned(),
                target: target_tag.to_owned(),
                compiled_entry: compiled_name.clone(),
                library_hash: output.library_hash,
                payload_expr:
                    "cranpose_ui_graphics::PrecompiledStagePayload::MetalLib(std::borrow::Cow::Borrowed(METALLIB))"
                        .to_owned(),
            });
        }
    }
    let count = rows.len();
    emit_stage_table(&mut out, &rows);
    (out, count)
}

pub(crate) fn emit_spirv_stages_rs(
    analyzed: &[AnalyzedShader],
    entries: &[spirv::SpirvEntry],
) -> (String, usize) {
    let mut out = String::new();
    let mut rows = Vec::new();
    for (idx, (shader, entry)) in analyzed.iter().zip(entries).enumerate() {
        let const_name = format!("SPV_{idx}");
        writeln!(
            out,
            "const {const_name}: &[u8] = include_bytes!({:?});",
            entry.packed_path.to_string_lossy()
        )
        .expect("writing to String cannot fail");
        let payload_expr = format!(
            "cranpose_ui_graphics::PrecompiledStagePayload::BinaryWords({})",
            packed_words(&const_name)
        );
        for ep in &shader.module.entry_points {
            rows.push(StageRow {
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                entry: ep.name.clone(),
                compiler_id: PRECOMPILED_COMPILER_NAGA_SPV.to_owned(),
                target: PRECOMPILED_TARGET_VULKAN_SPIRV.to_owned(),
                compiled_entry: ep.name.clone(),
                library_hash: entry.library_hash,
                payload_expr: payload_expr.clone(),
            });
        }
    }
    let count = rows.len();
    emit_stage_table(&mut out, &rows);
    (out, count)
}

pub(crate) fn emit_web_wgsl_stages_rs(
    analyzed: &[AnalyzedShader],
    entries: &[Option<wgsl::WebWgslEntry>],
) -> (String, usize) {
    let mut out = String::new();
    let mut rows = Vec::new();
    for (idx, (shader, entry)) in analyzed.iter().zip(entries).enumerate() {
        let Some(item) = entry else {
            continue;
        };
        let const_name = format!("WGSL_{idx}");
        writeln!(
            out,
            "const {const_name}: &str = include_str!({:?});",
            item.path.to_string_lossy()
        )
        .expect("writing to String cannot fail");
        let payload_expr = format!(
            "cranpose_ui_graphics::PrecompiledStagePayload::Wgsl(std::borrow::Cow::Borrowed({const_name}))"
        );
        for ep in &shader.module.entry_points {
            rows.push(StageRow {
                source_hash: shader.source_hash,
                overrides_hash: shader.overrides_hash,
                entry: ep.name.clone(),
                compiler_id: PRECOMPILED_COMPILER_NAGA_WGSL.to_owned(),
                target: PRECOMPILED_TARGET_WEB_WGSL.to_owned(),
                compiled_entry: ep.name.clone(),
                library_hash: item.library_hash,
                payload_expr: payload_expr.clone(),
            });
        }
    }
    let count = rows.len();
    if rows.is_empty() {
        return (emit_empty_stages_rs(), 0);
    }
    emit_stage_table(&mut out, &rows);
    (out, count)
}

pub(crate) fn emit_external_stages_rs(
    bundle_name: &str,
    out_dir: &Path,
    stages: &[(PrecompiledStageKey, PrecompiledStage)],
) -> Result<(String, usize), String> {
    if stages.is_empty() {
        return Ok((emit_empty_stages_rs(), 0));
    }
    let mut out = String::new();
    let mut rows = Vec::with_capacity(stages.len());
    for (idx, (key, stage)) in stages.iter().enumerate() {
        let payload_expr = match &stage.payload {
            PrecompiledStagePayload::BinaryWords(words) => {
                let (bytes, expr): (_, fn(&str) -> String) = match words {
                    PrecompiledWords::Plain(bytes) => (bytes, plain_words),
                    PrecompiledWords::Packed(bytes) => (bytes, packed_words),
                };
                let artifact = out_dir.join(format!("{bundle_name}_stage_{idx}.bin"));
                fs::write(&artifact, bytes)
                    .map_err(|err| format!("write `{}` failed: {err}", artifact.display()))?;
                let const_name = format!("EXT_STAGE_BIN_{idx}");
                writeln!(
                    out,
                    "const {const_name}: &[u8] = include_bytes!({:?});",
                    artifact.to_string_lossy()
                )
                .expect("writing to String cannot fail");
                format!(
                    "cranpose_ui_graphics::PrecompiledStagePayload::BinaryWords({})",
                    expr(&const_name)
                )
            }
            PrecompiledStagePayload::Wgsl(source) => {
                let artifact = out_dir.join(format!("{bundle_name}_stage_{idx}.wgsl"));
                fs::write(&artifact, source.as_ref())
                    .map_err(|err| format!("write `{}` failed: {err}", artifact.display()))?;
                let const_name = format!("EXT_STAGE_WGSL_{idx}");
                writeln!(
                    out,
                    "const {const_name}: &str = include_str!({:?});",
                    artifact.to_string_lossy()
                )
                .expect("writing to String cannot fail");
                format!(
                    "cranpose_ui_graphics::PrecompiledStagePayload::Wgsl(std::borrow::Cow::Borrowed({const_name}))"
                )
            }
            PrecompiledStagePayload::MetalLib(bytes) => {
                let artifact = out_dir.join(format!("{bundle_name}_stage_{idx}.metallib"));
                fs::write(&artifact, bytes.as_ref())
                    .map_err(|err| format!("write `{}` failed: {err}", artifact.display()))?;
                let const_name = format!("EXT_STAGE_METALLIB_{idx}");
                writeln!(
                    out,
                    "const {const_name}: &[u8] = include_bytes!({:?});",
                    artifact.to_string_lossy()
                )
                .expect("writing to String cannot fail");
                format!(
                    "cranpose_ui_graphics::PrecompiledStagePayload::MetalLib(std::borrow::Cow::Borrowed({const_name}))"
                )
            }
        };
        rows.push(StageRow {
            source_hash: key.source_hash,
            overrides_hash: key.overrides_hash,
            entry: key.entry.clone().into_owned(),
            compiler_id: key.compiler_id.clone().into_owned(),
            target: key.target.clone().into_owned(),
            compiled_entry: stage.compiled_entry.clone().into_owned(),
            library_hash: stage.library_hash,
            payload_expr,
        });
    }
    let count = rows.len();
    emit_stage_table(&mut out, &rows);
    Ok((out, count))
}
