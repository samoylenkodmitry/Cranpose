// Runtime loading of build-time precompiled shader bytecode (`.metallib` /
// SPIR-V) via `PASSTHROUGH_SHADERS` and offline-compiled Apple `MTLBinaryArchive`
// registration.

use std::{path::PathBuf, sync::Arc};

use cranpose_ui_graphics::{FxHashMap, PrecompiledShader};

use crate::lazy_resource::LazyGpuResource;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct PrecompiledJob {
    pub(crate) precompiled: Arc<PrecompiledShader>,
    pub(crate) module: LazyGpuResource<Option<wgpu::ShaderModule>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl PrecompiledJob {
    pub(crate) fn module(
        &self,
        device: &wgpu::Device,
        backend: wgpu::Backend,
    ) -> Option<&wgpu::ShaderModule> {
        self.module
            .get_or_init(backend, || {
                crate::pipeline_disk_cache::create_passthrough_shader_module(
                    device,
                    backend,
                    &self.precompiled,
                )
            })
            .as_ref()
    }

    pub(crate) fn build_pipeline(
        &self,
        device: &wgpu::Device,
        pipeline_cache: Option<&wgpu::PipelineCache>,
        layout: &wgpu::PipelineLayout,
        backend: wgpu::Backend,
        label: &str,
        color: wgpu::ColorTargetState,
    ) -> Option<wgpu::RenderPipeline> {
        let raw_module = self.module(device, backend)?;
        Some(crate::shared_shader::create_fullscreen_strip_pipeline(
            device,
            pipeline_cache,
            label,
            "RuntimeShader Effect Pipeline",
            layout,
            crate::shared_shader::StripStages {
                vertex: (raw_module, self.precompiled.vertex_entry.as_ref()),
                fragment: (raw_module, self.precompiled.fragment_entry.as_ref()),
                constants: &[],
            },
            (color, None),
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn prepare_job(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    modules: &mut FxHashMap<u64, LazyGpuResource<Option<wgpu::ShaderModule>>>,
    precompiled: Option<Arc<PrecompiledShader>>,
    constants: &[(&'static str, f64)],
) -> Option<PrecompiledJob> {
    if !constants.is_empty() {
        return None;
    }
    let pre = precompiled?;
    let lib_key = passthrough_module_key(device, backend, &pre)?;
    let shared = modules
        .entry(lib_key)
        .or_insert_with(|| LazyGpuResource::new("runtime-shader precompiled"))
        .clone();
    Some(PrecompiledJob {
        precompiled: pre,
        module: shared,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn passthrough_module_key(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    precompiled: &PrecompiledShader,
) -> Option<u64> {
    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return None;
    }
    let has_blob = match backend {
        wgpu::Backend::Metal => precompiled
            .metallib
            .as_deref()
            .is_some_and(|b| !b.is_empty()),
        wgpu::Backend::Vulkan => precompiled
            .spirv
            .as_deref()
            .is_some_and(|b| b.len() >= 20 && b.len().is_multiple_of(4)),
        _ => false,
    };
    has_blob.then_some(precompiled.library_hash)
}

/// Registers a read-only offline-compiled Metal binary archive file (for
/// example produced by `cranpose-shader-precompile` via `metal-tt`) so Metal
/// devices memory-map it alongside the writable disk cache.
///
/// When `target_archs` is non-empty, the archive is loaded only on Metal GPUs
/// whose architecture name (such as `"applegpu_g18p"`) is listed. On non-Apple
/// targets this is a no-op.
#[cfg(not(target_arch = "wasm32"))]
pub fn register_prebuilt_metal_archive(path: PathBuf, target_archs: &[&str]) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    wgpu::hal::metal::register_prebuilt_binary_archive_path(path, target_archs);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let _ = (path, target_archs);
}

/// Clears registered prebuilt Metal binary archives and resets hit/miss counters.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub fn clear_prebuilt_metal_archives() {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    wgpu::hal::metal::clear_prebuilt_binary_archives();
}

/// Returns `(hits, misses)` for passthrough pipelines against prebuilt Metal
/// binary archives.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub fn prebuilt_metal_archive_stats() -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return wgpu::hal::metal::prebuilt_binary_archive_stats();
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    (0, 0)
}
