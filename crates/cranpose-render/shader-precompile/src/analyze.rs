// WGSL parsing, validation, and static RuntimeShader analysis at build time.

use naga::ShaderStage;

pub(crate) struct AnalyzedShader {
    pub(crate) name: String,
    pub(crate) source_hash: u64,
    pub(crate) module: naga::Module,
    pub(crate) info: naga::valid::ModuleInfo,
    pub(crate) position_independent: bool,
    pub(crate) sizes_input: bool,
}

pub(crate) fn analyze_runtime_shader(name: &str, source: &str) -> Result<AnalyzedShader, String> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|err| format!("WGSL parse error in `{name}`: {err}"))?;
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
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let info = validator
        .validate(&module)
        .map_err(|err| format!("WGSL validation error in `{name}`: {err}"))?;
    let position_independent =
        cranpose_shader_passes::fragment_position_independent(&module, &info, fragment_index);
    let sizes_input = cranpose_shader_passes::queries_input_size(&module);
    let source_hash = cranpose_ui_graphics::runtime_shader_source_hash(source);
    Ok(AnalyzedShader {
        name: name.to_owned(),
        source_hash,
        module,
        info,
        position_independent,
        sizes_input,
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
