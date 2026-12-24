// Writes the Rust source of a bundle: a constant for each entry and the lookups.

use std::path::Path;

use cranpose_ui_graphics::FxHashSet;

use crate::{
    analyze::AnalyzedShader, binary_archive_filename, metal, metal_archive::BinaryArchiveOutput,
    spirv, wgsl,
};

pub(crate) fn emit_no_archive_consts(out: &mut String) {
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_FILE: Option<&str> = None;\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_ARCHS: &[&str] = &[];\n",
    );
}

pub(crate) fn emit_empty_rs() -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled(_name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variant(_source_hash: u64, _overrides_hash: u64) -> Option<cranpose_ui_graphics::PrecompiledShader> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variants() -> Vec<(u64, u64, cranpose_ui_graphics::PrecompiledShader)> { Vec::new() }\n",
    );
    out
}

pub(crate) struct GeneratedEntry {
    name: String,
    source_hash: u64,
    overrides_hash: u64,
    expr: String,
}

pub(crate) fn emit_lookup_fns(out: &mut String, entries: &[GeneratedEntry]) {
    out.push_str(
        "const ENTRIES: &[(&str, u64, u64, cranpose_ui_graphics::PrecompiledShader)] = &[\n",
    );
    let mut seen = FxHashSet::default();
    let mut unique_indices = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        out.push_str(&format!(
            "    ({:?}, 0x{:016x}u64, 0x{:016x}u64, {}),\n",
            entry.name, entry.source_hash, entry.overrides_hash, entry.expr
        ));
        if seen.insert((entry.source_hash, entry.overrides_hash)) {
            unique_indices.push(idx);
        }
    }
    out.push_str("];\nconst UNIQUE_VARIANTS: &[usize] = &[");
    for idx in unique_indices {
        out.push_str(&format!("{idx}, "));
    }
    out.push_str(
        "];\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled(name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   ENTRIES.iter().find(|e| e.0 == name).map(|e| (e.1, e.3.clone()))\n\
         }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variant(source_hash: u64, overrides_hash: u64) -> Option<cranpose_ui_graphics::PrecompiledShader> {\n\
         \x20   ENTRIES.iter().find(|e| e.1 == source_hash && e.2 == overrides_hash).map(|e| e.3.clone())\n\
         }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variants() -> Vec<(u64, u64, cranpose_ui_graphics::PrecompiledShader)> {\n\
         \x20   UNIQUE_VARIANTS.iter().map(|&idx| {\n\
         \x20       let (_, source_hash, overrides_hash, ref precompiled) = ENTRIES[idx];\n\
         \x20       (source_hash, overrides_hash, precompiled.clone())\n\
         \x20   }).collect()\n\
         }\n",
    );
}

pub(crate) struct PrecompiledExpr<'a> {
    pub(crate) vertex_entry: &'a str,
    pub(crate) fragment_entry: &'a str,
    pub(crate) metallib: &'a str,
    pub(crate) spirv: &'a str,
    pub(crate) wgsl: &'a str,
    pub(crate) library_hash: u64,
    pub(crate) metal_binary_archive: bool,
}

fn format_precompiled_expr(fields: &PrecompiledExpr<'_>, shader: &AnalyzedShader) -> String {
    format!(
        "cranpose_ui_graphics::PrecompiledShader {{\n\
         \x20           vertex_entry: std::borrow::Cow::Borrowed({:?}),\n\
         \x20           fragment_entry: std::borrow::Cow::Borrowed({:?}),\n\
         \x20           metallib: {},\n\
         \x20           spirv: {},\n\
         \x20           wgsl: {},\n\
         \x20           library_hash: 0x{:016x}u64,\n\
         \x20           metal_binary_archive: {},\n\
         \x20           position_independent: {},\n\
         \x20           sizes_input: {},\n\
         \x20       }}",
        fields.vertex_entry,
        fields.fragment_entry,
        fields.metallib,
        fields.spirv,
        fields.wgsl,
        fields.library_hash,
        fields.metal_binary_archive,
        shader.position_independent,
        shader.sizes_input,
    )
}

pub(crate) fn generated_entry(
    shader: &AnalyzedShader,
    fields: &PrecompiledExpr<'_>,
) -> GeneratedEntry {
    GeneratedEntry {
        name: shader.name.clone(),
        source_hash: shader.source_hash,
        overrides_hash: shader.overrides_hash,
        expr: format_precompiled_expr(fields, shader),
    }
}

pub(crate) fn emit_wgsl_only_rs(analyzed: &[AnalyzedShader]) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    let fields = PrecompiledExpr {
        vertex_entry: "fullscreen_vs",
        fragment_entry: "effect_fs",
        metallib: "None",
        spirv: "None",
        wgsl: "None",
        library_hash: 0,
        metal_binary_archive: false,
    };
    let entries: Vec<GeneratedEntry> = analyzed
        .iter()
        .map(|shader| generated_entry(shader, &fields))
        .collect();
    emit_lookup_fns(&mut out, &entries);
    out
}

pub(crate) fn emit_metallib_rs(
    bundle_name: &str,
    analyzed: &[AnalyzedShader],
    lib: &metal::MetalLibOutput,
    archive: Option<&BinaryArchiveOutput>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "const METALLIB: &[u8] = include_bytes!({:?});\n",
        lib.path.to_string_lossy()
    ));
    match archive {
        Some(built) => {
            let filename = binary_archive_filename(bundle_name);
            out.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_FILE: Option<&str> = Some({filename:?});\n"
            ));
            out.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_ARCHS: &[&str] = &{:?};\n",
                built.archs
            ));
        }
        None => emit_no_archive_consts(&mut out),
    }
    let has_binary_archive = archive.is_some();
    let entries: Vec<GeneratedEntry> = analyzed
        .iter()
        .zip(&lib.fragment_entries)
        .map(|(shader, frag)| {
            let fields = PrecompiledExpr {
                vertex_entry: &lib.vertex_entry,
                fragment_entry: frag,
                metallib: "Some(std::borrow::Cow::Borrowed(METALLIB))",
                spirv: "None",
                wgsl: "None",
                library_hash: lib.library_hash,
                metal_binary_archive: has_binary_archive,
            };
            generated_entry(shader, &fields)
        })
        .collect();
    emit_lookup_fns(&mut out, &entries);
    out
}

#[derive(Clone, Copy)]
enum PayloadField {
    SpirV,
    WebWgsl,
}

fn emit_per_shader_rs(
    analyzed: &[AnalyzedShader],
    files: &[Option<(&Path, u64)>],
    payload: PayloadField,
) -> String {
    let mut out = String::new();
    emit_no_archive_consts(&mut out);
    let include_macro = match payload {
        PayloadField::SpirV => "include_bytes!",
        PayloadField::WebWgsl => "include_str!",
    };
    let generated: Vec<GeneratedEntry> = analyzed
        .iter()
        .zip(files)
        .map(|(shader, file)| {
            let expr = file.map(|(path, _)| {
                format!(
                    "Some(std::borrow::Cow::Borrowed({include_macro}({:?})))",
                    path.to_string_lossy()
                )
            });
            let (spirv, wgsl) = match (payload, expr.as_deref()) {
                (PayloadField::SpirV, Some(expr)) => (expr, "None"),
                (PayloadField::WebWgsl, Some(expr)) => ("None", expr),
                (_, None) => ("None", "None"),
            };
            let fields = PrecompiledExpr {
                vertex_entry: "fullscreen_vs",
                fragment_entry: "effect_fs",
                metallib: "None",
                spirv,
                wgsl,
                library_hash: file.map_or(0, |(_, hash)| hash),
                metal_binary_archive: false,
            };
            generated_entry(shader, &fields)
        })
        .collect();
    emit_lookup_fns(&mut out, &generated);
    out
}

pub(crate) fn emit_spirv_rs(analyzed: &[AnalyzedShader], entries: &[spirv::SpirvEntry]) -> String {
    let files: Vec<Option<(&Path, u64)>> = entries
        .iter()
        .map(|e| Some((e.path.as_path(), e.library_hash)))
        .collect();
    emit_per_shader_rs(analyzed, &files, PayloadField::SpirV)
}

pub(crate) fn emit_web_wgsl_rs(
    analyzed: &[AnalyzedShader],
    entries: &[Option<wgsl::WebWgslEntry>],
) -> String {
    let files: Vec<Option<(&Path, u64)>> = entries
        .iter()
        .map(|entry| entry.as_ref().map(|e| (e.path.as_path(), e.library_hash)))
        .collect();
    emit_per_shader_rs(analyzed, &files, PayloadField::WebWgsl)
}
