// The sizes of the device memory blocks that small resources share, from the
// first block to the largest. Memory that the CPU sees, which is all memory of
// a mobile GPU, comes in blocks of half the size. The default `Performance`
// preset reserves 128 MB of device memory and 64 MB of host memory up front.
#[cfg(target_os = "android")]
const DEVICE_MEMORY_BLOCK_BYTES: core::ops::Range<u64> = 1024 * 1024..8 * 1024 * 1024;
// Mesa cuts each allocation of up to 1 MB from a slab of up to 8 MB that no
// other size shares, so a desktop's blocks are larger.
#[cfg(not(target_os = "android"))]
const DEVICE_MEMORY_BLOCK_BYTES: core::ops::Range<u64> = 4 * 1024 * 1024..8 * 1024 * 1024;

pub(crate) fn device_descriptor(
    label: &str,
    required_features: wgpu::Features,
    required_limits: wgpu::Limits,
) -> wgpu::DeviceDescriptor<'_> {
    wgpu::DeviceDescriptor {
        label: Some(label),
        required_features,
        required_limits,
        memory_hints: wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: DEVICE_MEMORY_BLOCK_BYTES,
        },
        ..Default::default()
    }
}

pub(crate) fn mobile_device_limits(adapter_limits: wgpu::Limits) -> wgpu::Limits {
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter_limits.clone());
    limits.max_uniform_buffer_binding_size = adapter_limits
        .max_uniform_buffer_binding_size
        .min(wgpu::Limits::default().max_uniform_buffer_binding_size);
    limits.max_compute_workgroup_storage_size = adapter_limits.max_compute_workgroup_storage_size;
    limits.max_compute_invocations_per_workgroup =
        adapter_limits.max_compute_invocations_per_workgroup;
    limits.max_compute_workgroup_size_x = adapter_limits.max_compute_workgroup_size_x;
    limits.max_compute_workgroup_size_y = adapter_limits.max_compute_workgroup_size_y;
    limits.max_compute_workgroup_size_z = adapter_limits.max_compute_workgroup_size_z;
    limits.max_compute_workgroups_per_dimension =
        adapter_limits.max_compute_workgroups_per_dimension;
    limits.max_storage_buffer_binding_size = adapter_limits.max_storage_buffer_binding_size;
    limits.max_storage_buffers_per_shader_stage =
        adapter_limits.max_storage_buffers_per_shader_stage;
    limits.max_storage_textures_per_shader_stage =
        adapter_limits.max_storage_textures_per_shader_stage;
    limits.max_dynamic_storage_buffers_per_pipeline_layout =
        adapter_limits.max_dynamic_storage_buffers_per_pipeline_layout;
    limits
}

#[cfg(test)]
#[path = "tests/gpu_limits_tests.rs"]
mod tests;
