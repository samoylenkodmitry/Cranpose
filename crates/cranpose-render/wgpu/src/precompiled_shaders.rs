// Runtime loading of build-time precompiled shader bytecode (`.metallib` /
// SPIR-V) via `PASSTHROUGH_SHADERS`, built-in framework runtime shader lookup,
// app-registered specialized variant overrides, and offline-compiled Apple
// `MTLBinaryArchive` registration.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock, PoisonError, RwLock},
};

use cranpose_ui_graphics::{FxHashMap, PrecompiledShader};

use crate::lazy_resource::LazyGpuResource;

#[cfg(not(target_arch = "wasm32"))]
mod framework_runtime_shaders {
    include!(concat!(env!("OUT_DIR"), "/framework_runtime_shaders.rs"));
}

#[cfg(not(target_arch = "wasm32"))]
type RegisteredVariantMap = FxHashMap<(u64, u64), Arc<PrecompiledShader>>;

#[cfg(not(target_arch = "wasm32"))]
static REGISTERED_VARIANTS: OnceLock<RwLock<RegisteredVariantMap>> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn registered_variants() -> &'static RwLock<RegisteredVariantMap> {
    REGISTERED_VARIANTS.get_or_init(|| RwLock::new(FxHashMap::default()))
}

/// Registers a precompiled runtime shader variant keyed by
/// `(source_hash, overrides_hash)`.
///
/// Registered entries take priority over built-in framework bytecode so
/// applications shipping offline `metal-tt` native binary archives can supply
/// archive-backed specialized variants (such as Liquid Glass presets) for
/// synchronous Frame 0 rendering.
#[cfg(not(target_arch = "wasm32"))]
pub fn register_precompiled_shader_variant(
    source_hash: u64,
    overrides_hash: u64,
    precompiled: PrecompiledShader,
) {
    let mut map = registered_variants()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    map.insert((source_hash, overrides_hash), Arc::new(precompiled));
}

/// Registers a batch of precompiled runtime shader variants produced by
/// `cranpose-shader-precompile`'s generated `precompiled_variants()` helper.
#[cfg(not(target_arch = "wasm32"))]
pub fn register_precompiled_shader_variants(
    variants: impl IntoIterator<Item = (u64, u64, PrecompiledShader)>,
) {
    let mut map = registered_variants()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    for (source_hash, overrides_hash, precompiled) in variants {
        map.insert((source_hash, overrides_hash), Arc::new(precompiled));
    }
}

/// Clears app-registered precompiled shader variants.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub fn clear_registered_precompiled_shader_variants() {
    let mut map = registered_variants()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    map.clear();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn lookup_precompiled(
    source_hash: u64,
    overrides_hash: u64,
    shader_attached: Option<&Arc<PrecompiledShader>>,
) -> Option<Arc<PrecompiledShader>> {
    if overrides_hash == 0
        && let Some(pre) = shader_attached
    {
        return Some(Arc::clone(pre));
    }
    if overrides_hash != 0 && cranpose_core::DIAGNOSTICS.no_shader_fold.equals("1") {
        return None;
    }
    if let Some(pre) = registered_variants()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(source_hash, overrides_hash))
        .cloned()
    {
        return Some(pre);
    }
    framework_runtime_shaders::precompiled_variant(source_hash, overrides_hash).map(Arc::new)
}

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
    (source_hash, overrides_hash, forced_hash): (u64, u64, u64),
    precompiled: Option<&Arc<PrecompiledShader>>,
) -> Option<PrecompiledJob> {
    if forced_hash != 0 {
        return None;
    }
    let pre = lookup_precompiled(source_hash, overrides_hash, precompiled)?;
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
