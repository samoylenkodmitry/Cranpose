// WGSL parsing, validation, override specialization, and static RuntimeShader analysis at build time.

use naga::ShaderStage;

pub(crate) struct AnalyzedShader {
    pub(crate) name: String,
    pub(crate) source_hash: u64,
    pub(crate) overrides_hash: u64,
    pub(crate) module: naga::Module,
    pub(crate) info: naga::valid::ModuleInfo,
    pub(crate) position_independent: bool,
    pub(crate) sizes_input: bool,
    pub(crate) operations: u64,
}

impl AnalyzedShader {
    // Names the file that the writer `format` makes of this module. Two modules
    // of one source with the same constants differ by their entry points, and
    // two versions of naga or of the passes write one module in two ways.
    pub(crate) fn file_key(&self, format: &str) -> u64 {
        let mut key = format!(
            "{format}:{:x}:{:x}:{:016x}:{:016x}",
            naga::SOURCE_KEY,
            cranpose_shader_passes::SOURCE_KEY,
            self.source_hash,
            self.overrides_hash
        );
        for entry in &self.module.entry_points {
            key.push(':');
            key.push_str(&entry.name);
        }
        fnv1a_bytes(key.as_bytes())
    }
}

pub(crate) fn canonicalize_overrides(constants: &[(&str, f64)]) -> (Vec<(String, f64)>, u64) {
    if constants.is_empty() {
        return (Vec::new(), 0);
    }
    let mut sorted: Vec<(String, f64)> = Vec::with_capacity(constants.len());
    for &(name, value) in constants {
        match sorted.binary_search_by(|(existing, _)| existing.as_str().cmp(name)) {
            Ok(idx) => sorted[idx].1 = value,
            Err(idx) => sorted.insert(idx, (name.to_owned(), value)),
        }
    }
    let hash = cranpose_ui_graphics::runtime_shader_overrides_hash(
        sorted.iter().map(|(name, value)| (name.as_str(), *value)),
    );
    (sorted, hash)
}

fn validate_module(name: &str, module: &naga::Module) -> Result<naga::valid::ModuleInfo, String> {
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator
        .validate(module)
        .map_err(|err| format!("WGSL validation error in `{name}`: {err}"))
}

fn specialize_and_fold(
    name: &str,
    module: naga::Module,
    info: naga::valid::ModuleInfo,
    constants: &[(String, f64)],
) -> Result<(naga::Module, naga::valid::ModuleInfo), String> {
    if module.overrides.is_empty() && constants.is_empty() {
        return Ok((module, info));
    }
    let pipeline_constants: naga::back::PipelineConstants = constants
        .iter()
        .map(|(key, value)| (key.clone(), *value))
        .collect();
    let (specialized, _) = naga::back::pipeline_constants::process_overrides(
        &module,
        &info,
        None,
        &pipeline_constants,
    )
    .map_err(|err| format!("override specialization failed in `{name}`: {err:?}"))?;
    let mut folded = specialized.into_owned();
    cranpose_shader_passes::fold(&mut folded);

    let mut flattened = folded.clone();
    if cranpose_shader_passes::flatten(&mut flattened).is_ok() {
        naga::compact::compact(&mut flattened, naga::compact::KeepUnused::No);
        if let Ok(flat_info) = validate_module(name, &flattened) {
            return Ok((flattened, flat_info));
        }
    }

    naga::compact::compact(&mut folded, naga::compact::KeepUnused::No);
    let folded_info = validate_module(name, &folded)?;
    Ok((folded, folded_info))
}

pub(crate) fn analyze_runtime_shader(
    name: &str,
    source: &str,
    constants: &[(&str, f64)],
) -> Result<AnalyzedShader, String> {
    specialize(analyze_facts(name, source)?, constants)
}

// The shader as its text stands, with every constant open.
pub(crate) fn analyze_facts(name: &str, source: &str) -> Result<AnalyzedShader, String> {
    let module = parse_module(name, source)?;
    let entry = |stage: ShaderStage, ep_name: &str| {
        module
            .entry_points
            .iter()
            .position(|ep| ep.stage == stage && ep.name == ep_name)
    };
    if entry(ShaderStage::Vertex, "fullscreen_vs").is_none() {
        return Err(format!(
            "`{name}` is missing required vertex entry point `fullscreen_vs`"
        ));
    }
    let Some(fragment_index) = entry(ShaderStage::Fragment, "effect_fs") else {
        return Err(format!(
            "`{name}` is missing required fragment entry point `effect_fs`"
        ));
    };
    analyze_module(name, source, module, Some(fragment_index))
}

pub(crate) fn analyze_module_entries(
    name: &str,
    source: &str,
    constants: &[(&str, f64)],
    keep_entries: &[&str],
) -> Result<AnalyzedShader, String> {
    let mut module = parse_module(name, source)?;
    if module.entry_points.is_empty() {
        return Err(format!("`{name}` declares no shader entry points"));
    }
    if !keep_entries.is_empty() {
        for &wanted in keep_entries {
            if !module.entry_points.iter().any(|ep| ep.name == wanted) {
                return Err(format!(
                    "`{name}` is missing requested entry point `{wanted}`"
                ));
            }
        }
        module
            .entry_points
            .retain(|ep| keep_entries.iter().any(|wanted| *wanted == ep.name));
    }
    let fragment_index = module
        .entry_points
        .iter()
        .position(|ep| ep.stage == ShaderStage::Fragment && ep.name == "effect_fs");
    let analyzed = analyze_module(name, source, module, fragment_index)?;
    specialize(analyzed, constants)
}

fn parse_module(name: &str, source: &str) -> Result<naga::Module, String> {
    naga::front::wgsl::parse_str(source)
        .map_err(|err| format!("WGSL parse error in `{name}`: {err}"))
}

fn analyze_module(
    name: &str,
    source: &str,
    module: naga::Module,
    fragment_index: Option<usize>,
) -> Result<AnalyzedShader, String> {
    let info = validate_module(name, &module)?;
    let position_independent = fragment_index.is_some_and(|index| {
        cranpose_shader_passes::fragment_position_independent(&module, &info, index)
    });
    let sizes_input =
        fragment_index.is_some() && cranpose_shader_passes::queries_input_size(&module);
    let operations = fragment_index.map_or(0, |index| {
        cranpose_shader_passes::fragment_operations(&module, &info, index)
    });
    Ok(AnalyzedShader {
        name: name.to_owned(),
        source_hash: cranpose_ui_graphics::runtime_shader_source_hash(source),
        overrides_hash: 0,
        module,
        info,
        position_independent,
        sizes_input,
        operations,
    })
}

fn specialize(
    analyzed: AnalyzedShader,
    constants: &[(&str, f64)],
) -> Result<AnalyzedShader, String> {
    let (sorted_constants, overrides_hash) = canonicalize_overrides(constants);
    let (module, info) = specialize_and_fold(
        &analyzed.name,
        analyzed.module,
        analyzed.info,
        &sorted_constants,
    )?;
    Ok(AnalyzedShader {
        overrides_hash,
        module,
        info,
        ..analyzed
    })
}

pub(crate) fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
