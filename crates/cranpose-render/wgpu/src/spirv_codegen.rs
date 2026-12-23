// Writes one folded shader stage as Vulkan SPIR-V, as `wgpu-hal` would write
// it for the pipeline layout that the stage's bindings come from.

use std::collections::BTreeMap;

use crate::folded_stage_cache::fnv1a_bytes;

// Names the code that turns a specialized stage into SPIR-V with this file's
// writer options.
pub(crate) const SOURCE_KEY: u64 = fnv1a_bytes(include_bytes!("spirv_codegen.rs"))
    ^ fnv1a_bytes(include_bytes!("shared_shader.rs")).rotate_left(1);

pub(crate) const MAX_STAGE_BYTES: usize = 1024 * 1024;
const SPIRV_MAGIC_LE: [u8; 4] = 0x0723_0203_u32.to_le_bytes();

pub(crate) fn valid_spirv_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 20
        && bytes.len() <= MAX_STAGE_BYTES
        && bytes.len().is_multiple_of(4)
        && bytes[..4] == SPIRV_MAGIC_LE
}

// The descriptor slots of a pipeline layout's bindings, and what names them.
pub(crate) struct StageBindings {
    pub(crate) map: naga::back::spv::BindingMap,
    pub(crate) key: u64,
}

impl StageBindings {
    // `groups` holds each bind group with the WGSL bindings of its layout.
    pub(crate) fn of(groups: &[(u32, &[u32])]) -> Self {
        let mut map = naga::back::spv::BindingMap::default();
        let mut slots = Vec::new();
        for &(group, bindings) in groups {
            let mut sorted: Vec<u32> = bindings.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            for (dense, wgsl_binding) in (0u32..).zip(sorted) {
                insert_binding(&mut map, group, wgsl_binding, dense);
                for number in [group, wgsl_binding, dense] {
                    slots.extend_from_slice(&number.to_le_bytes());
                }
            }
        }
        Self {
            map,
            key: fnv1a_bytes(&slots),
        }
    }
}

// Matches `wgpu-hal`'s Vulkan bind-group compaction: each group's sorted
// WGSL bindings map densely onto Vulkan descriptor indices `0..len`.
fn insert_binding(
    map: &mut naga::back::spv::BindingMap,
    group: u32,
    wgsl_binding: u32,
    dense: u32,
) {
    map.insert(
        naga::ResourceBinding {
            group,
            binding: wgsl_binding,
        },
        naga::back::spv::BindingInfo {
            descriptor_set: group,
            binding: dense,
            binding_array_size: None,
            external_texture: false,
        },
    );
}

// Derives an identity binding map from an uncompacted WGSL module only when
// every group's bindings are dense (`0..len`), refusing to guess for sparse
// layouts that `wgpu-hal` compacts.
pub(crate) fn dense_binding_map_from_module(
    module: &naga::Module,
) -> Option<naga::back::spv::BindingMap> {
    let mut by_group: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (_, var) in module.global_variables.iter() {
        if let Some(binding) = var.binding {
            by_group
                .entry(binding.group)
                .or_default()
                .push(binding.binding);
        }
    }
    let mut map = naga::back::spv::BindingMap::default();
    for (group, mut bindings) in by_group {
        bindings.sort_unstable();
        bindings.dedup();
        for (dense, wgsl_binding) in (0u32..).zip(bindings) {
            if wgsl_binding != dense {
                return None;
            }
            insert_binding(&mut map, group, wgsl_binding, dense);
        }
    }
    Some(map)
}

fn vulkan_spv_options(
    binding_map: naga::back::spv::BindingMap,
) -> naga::back::spv::Options<'static> {
    use naga::back::spv;
    // Match `shader-precompile` and `wgpu-hal` Vulkan flags (`FORCE_POINT_SIZE`
    // only, no `ADJUST_COORDINATE_SPACE`, no `LABEL_VARYINGS` for Adreno, and
    // `fake_missing_bindings: false` so every descriptor matches the Vulkan layout).
    spv::Options {
        lang_version: (1, 0),
        flags: spv::WriterFlags::FORCE_POINT_SIZE,
        capabilities: Some(
            [
                spv::Capability::Shader,
                spv::Capability::Matrix,
                spv::Capability::Sampled1D,
                spv::Capability::Image1D,
                spv::Capability::ImageQuery,
                spv::Capability::DerivativeControl,
                spv::Capability::StorageImageExtendedFormats,
            ]
            .into_iter()
            .collect(),
        ),
        bounds_check_policies: naga::proc::BoundsCheckPolicies {
            index: naga::proc::BoundsCheckPolicy::Restrict,
            buffer: naga::proc::BoundsCheckPolicy::Restrict,
            image_load: naga::proc::BoundsCheckPolicy::Restrict,
            binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
        },
        zero_initialize_workgroup_memory: spv::ZeroInitializeWorkgroupMemoryMode::Polyfill,
        force_loop_bounding: true,
        use_storage_input_output_16: false,
        fake_missing_bindings: false,
        binding_map,
        ..spv::Options::default()
    }
}

pub(crate) fn compile_naga_to_spirv(
    module: &naga::Module,
    stage: naga::ShaderStage,
    entry: &str,
    binding_map: naga::back::spv::BindingMap,
) -> Option<Vec<u8>> {
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(module)
    .ok()?;
    let pipeline_options = naga::back::spv::PipelineOptions {
        shader_stage: stage,
        entry_point: entry.to_owned(),
    };
    let words = naga::back::spv::write_vec(
        module,
        &info,
        &vulkan_spv_options(binding_map),
        Some(&pipeline_options),
    )
    .ok()?;
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    valid_spirv_bytes(&bytes).then_some(bytes)
}
