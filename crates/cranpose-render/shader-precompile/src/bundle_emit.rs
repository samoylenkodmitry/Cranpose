// Writes the Rust source of a bundle: a constant for each entry and the lookups.

use cranpose_ui_graphics::FxHashSet;

use crate::{
    analyze::AnalyzedShader, binary_archive_filename, metal, metal_archive::BinaryArchiveOutput,
    spirv, wgsl,
};

// The source that a build writes: its constants, then the lookups of its
// entries.
pub(crate) struct GeneratedBundle {
    pub(crate) code: String,
    pub(crate) entries: Vec<GeneratedEntry>,
}

impl GeneratedBundle {
    pub(crate) fn without_archive(entries: Vec<GeneratedEntry>) -> Self {
        let mut code = String::new();
        emit_no_archive_consts(&mut code);
        Self { code, entries }
    }

    pub(crate) fn finish(mut self, facts: &[AnalyzedShader]) -> String {
        self.entries.extend(facts_entries(facts));
        if self.entries.is_empty() {
            emit_empty_lookup_fns(&mut self.code);
        } else {
            emit_lookup_fns(&mut self.code, &self.entries);
        }
        self.code
    }
}

fn emit_no_archive_consts(out: &mut String) {
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_FILE: Option<&str> = None;\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub const BINARY_ARCHIVE_ARCHS: &[&str] = &[];\n",
    );
}

fn emit_empty_lookup_fns(out: &mut String) {
    out.push_str(
        "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled(_name: &str) -> Option<(u64, cranpose_ui_graphics::PrecompiledShader)> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variant(_source_hash: u64, _overrides_hash: u64) -> Option<cranpose_ui_graphics::PrecompiledShader> { None }\n\
         #[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\n\
         pub fn precompiled_variants() -> Vec<(u64, u64, cranpose_ui_graphics::PrecompiledShader)> { Vec::new() }\n",
    );
}

pub(crate) struct GeneratedEntry {
    name: String,
    source_hash: u64,
    overrides_hash: u64,
    expr: String,
}

fn emit_lookup_fns(out: &mut String, entries: &[GeneratedEntry]) {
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
         \x20           operations: {}u64,\n\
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
        shader.operations,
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

pub(crate) fn emit_wgsl_only_rs(analyzed: &[AnalyzedShader]) -> GeneratedBundle {
    GeneratedBundle::without_archive(facts_entries(analyzed).collect())
}

fn facts_entries(analyzed: &[AnalyzedShader]) -> impl Iterator<Item = GeneratedEntry> + use<'_> {
    analyzed
        .iter()
        .map(|shader| fullscreen_entry(shader, ["None"; 2], 0))
}

pub(crate) fn emit_metallib_rs(
    bundle_name: &str,
    analyzed: &[AnalyzedShader],
    lib: &metal::MetalLibOutput,
    archive: Option<&BinaryArchiveOutput>,
) -> GeneratedBundle {
    let mut code = String::new();
    code.push_str(&format!(
        "const METALLIB: &[u8] = include_bytes!({:?});\n",
        lib.path.to_string_lossy()
    ));
    match archive {
        Some(built) => {
            let filename = binary_archive_filename(bundle_name);
            code.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_FILE: Option<&str> = Some({filename:?});\n"
            ));
            code.push_str(&format!(
                "#[allow(dead_code, unreachable_pub, reason = \"generated shader bundle helpers\")]\npub const BINARY_ARCHIVE_ARCHS: &[&str] = &{:?};\n",
                built.archs
            ));
        }
        None => emit_no_archive_consts(&mut code),
    }
    let has_binary_archive = archive.is_some();
    let entries = analyzed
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
    GeneratedBundle { code, entries }
}

// The words that an external compiler wrote, for the backend that reads them.
pub(crate) fn plain_words(bytes: &str) -> String {
    format!("cranpose_ui_graphics::PrecompiledWords::Plain(std::borrow::Cow::Borrowed({bytes}))")
}

// The words in the file that `spirv::SpirvEntry` names.
pub(crate) fn packed_words(bytes: &str) -> String {
    format!("cranpose_ui_graphics::PrecompiledWords::Packed(std::borrow::Cow::Borrowed({bytes}))")
}

fn fullscreen_entry(
    shader: &AnalyzedShader,
    [spirv, wgsl]: [&str; 2],
    library_hash: u64,
) -> GeneratedEntry {
    let fields = PrecompiledExpr {
        vertex_entry: "fullscreen_vs",
        fragment_entry: "effect_fs",
        metallib: "None",
        spirv,
        wgsl,
        library_hash,
        metal_binary_archive: false,
    };
    generated_entry(shader, &fields)
}

pub(crate) fn emit_spirv_rs(
    analyzed: &[AnalyzedShader],
    entries: &[spirv::SpirvEntry],
) -> GeneratedBundle {
    let entries = analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| {
            let path = entry.packed_path.to_string_lossy();
            let words = packed_words(&format!("include_bytes!({path:?})"));
            fullscreen_entry(
                shader,
                [&format!("Some({words})"), "None"],
                entry.library_hash,
            )
        })
        .collect();
    GeneratedBundle::without_archive(entries)
}

pub(crate) fn emit_web_wgsl_rs(
    analyzed: &[AnalyzedShader],
    entries: &[Option<wgsl::WebWgslEntry>],
) -> GeneratedBundle {
    let entries = analyzed
        .iter()
        .zip(entries)
        .map(|(shader, entry)| match entry {
            Some(entry) => {
                let path = entry.path.to_string_lossy();
                let text = format!("Some(std::borrow::Cow::Borrowed(include_str!({path:?})))");
                fullscreen_entry(shader, ["None", &text], entry.library_hash)
            }
            None => fullscreen_entry(shader, ["None"; 2], 0),
        })
        .collect();
    GeneratedBundle::without_archive(entries)
}
