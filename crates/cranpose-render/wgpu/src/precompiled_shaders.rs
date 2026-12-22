// Runtime loading of build-time precompiled shader bytecode (`.metallib` /
// SPIR-V via `PASSTHROUGH_SHADERS` on native targets, pre-folded compact WGSL
// on WebGPU), built-in framework runtime shader lookup, app-registered
// specialized variant overrides, and offline-compiled Apple `MTLBinaryArchive`
// registration.

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use cranpose_ui_graphics::{FxHashMap, PrecompiledShader};

use crate::lazy_resource::LazyGpuResource;

mod framework_runtime_shaders {
    include!(concat!(env!("OUT_DIR"), "/framework_runtime_shaders.rs"));
}

mod manifest_runtime_shaders {
    include!(concat!(env!("OUT_DIR"), "/manifest_runtime_shaders.rs"));
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
static BUNDLED_ARCHIVES_REGISTERED: AtomicBool = AtomicBool::new(false);

type RegisteredVariantMap = FxHashMap<(u64, u64), Arc<PrecompiledShader>>;

static REGISTERED_VARIANTS: OnceLock<RwLock<RegisteredVariantMap>> = OnceLock::new();

fn registered_variants() -> &'static RwLock<RegisteredVariantMap> {
    REGISTERED_VARIANTS.get_or_init(|| RwLock::new(FxHashMap::default()))
}

/// Registers a precompiled runtime shader variant keyed by
/// `(source_hash, overrides_hash)`.
///
/// Registered entries take priority over built-in framework bytecode so
/// applications shipping offline `metal-tt` native binary archives (or custom
/// WebGPU pre-folded WGSL bundles) can supply specialized variants (such as
/// Liquid Glass presets).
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
#[cfg(feature = "test-support")]
pub fn clear_registered_precompiled_shader_variants() {
    let mut map = registered_variants()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    map.clear();
}

pub(crate) fn lookup_precompiled_facts(
    source_hash: u64,
    shader_attached: Option<&Arc<PrecompiledShader>>,
) -> Option<crate::shader_cache::ModuleFacts> {
    let from = |pre: &PrecompiledShader| crate::shader_cache::ModuleFacts {
        position_independent: pre.position_independent,
        sizes_input: pre.sizes_input,
    };
    if let Some(pre) = shader_attached {
        return Some(from(pre));
    }
    if let Some(facts) = registered_variants()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(source_hash, 0))
        .map(|pre| from(pre))
    {
        return Some(facts);
    }
    if let Some(pre) = manifest_runtime_shaders::precompiled_variant(source_hash, 0) {
        return Some(from(&pre));
    }
    if let Some(pre) =
        cranpose_ui_graphics::runtime_shader_registry::lookup_registered_precompiled(source_hash, 0)
    {
        return Some(from(&pre));
    }
    framework_runtime_shaders::precompiled_variant(source_hash, 0).map(|pre| from(&pre))
}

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
    if let Some(pre) = manifest_runtime_shaders::precompiled_variant(source_hash, overrides_hash) {
        return Some(Arc::new(pre));
    }
    if let Some(pre) = cranpose_ui_graphics::runtime_shader_registry::lookup_registered_precompiled(
        source_hash,
        overrides_hash,
    ) {
        return Some(Arc::new(pre));
    }
    framework_runtime_shaders::precompiled_variant(source_hash, overrides_hash).map(Arc::new)
}

#[derive(Clone)]
pub(crate) struct PrecompiledJob {
    pub(crate) precompiled: Arc<PrecompiledShader>,
    pub(crate) module: LazyGpuResource<Option<wgpu::ShaderModule>>,
}

impl PrecompiledJob {
    pub(crate) fn module(
        &self,
        device: &wgpu::Device,
        backend: wgpu::Backend,
    ) -> Option<&wgpu::ShaderModule> {
        self.module
            .get_or_init(backend, || {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    crate::pipeline_disk_cache::create_passthrough_shader_module(
                        device,
                        backend,
                        &self.precompiled,
                    )
                }
                #[cfg(target_arch = "wasm32")]
                {
                    if backend != wgpu::Backend::BrowserWebGpu {
                        return None;
                    }
                    let wgsl = self.precompiled.wgsl.as_deref().filter(|w| !w.is_empty())?;
                    Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some("RuntimeShader Pre-Folded WGSL"),
                        source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(wgsl)),
                    }))
                }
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
                fragment_constants: &[],
            },
            (color, None),
        ))
    }
}

pub(crate) fn prepare_job(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    get_slot: impl FnOnce(u64) -> LazyGpuResource<Option<wgpu::ShaderModule>>,
    (source_hash, overrides_hash, forced_hash): (u64, u64, u64),
    precompiled: Option<&Arc<PrecompiledShader>>,
) -> Option<PrecompiledJob> {
    if forced_hash != 0 {
        return None;
    }
    let pre = lookup_precompiled(source_hash, overrides_hash, precompiled)?;
    let lib_key = precompiled_module_key(device, backend, &pre)?;
    let shared = get_slot(lib_key);
    Some(PrecompiledJob {
        precompiled: pre,
        module: shared,
    })
}

fn precompiled_module_key(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    precompiled: &PrecompiledShader,
) -> Option<u64> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = device;
        let has_wgsl = backend == wgpu::Backend::BrowserWebGpu
            && precompiled.wgsl.as_deref().is_some_and(|w| !w.is_empty());
        has_wgsl.then_some(precompiled.library_hash)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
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
            wgpu::Backend::Noop => {
                precompiled
                    .spirv
                    .as_deref()
                    .is_some_and(|b| !b.is_empty() && b.len().is_multiple_of(4))
                    || precompiled.wgsl.as_deref().is_some_and(|w| !w.is_empty())
            }
            _ => false,
        };
        has_blob.then_some(precompiled.library_hash ^ u64::from(precompiled.metal_binary_archive))
    }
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

/// Locates a bundled offline-compiled Metal binary archive by `filename` inside
/// the application or extension bundle (checking beside the executable, in
/// `../Resources/`, in the containing `.app` bundle `../../` for iOS app
/// extensions, and inside `PlugIns/*.appex/` for iOS host apps) and registers
/// it for `target_archs`.
///
/// On non-Apple targets or when `filename` is `None`, this is a no-op.
pub fn register_bundle_metal_archive(filename: Option<&str>, target_archs: &[&str]) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some(name) = filename
        && !name.is_empty()
        && let Some(found) = find_bundle_metal_archive(name)
    {
        wgpu::hal::metal::register_prebuilt_binary_archive_path(found, target_archs);
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let _ = (filename, target_archs);
}

/// Auto-registers any bundled Apple `MTLBinaryArchive` files generated at build
/// time for Cranpose's manifest and framework runtime shader bundles.
///
/// Safe to call multiple times; registration runs once per process (and resets
/// if `clear_prebuilt_metal_archives` is called in tests). On non-Apple targets
/// this is a no-op.
pub fn register_bundled_metal_archives() {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        if BUNDLED_ARCHIVES_REGISTERED.swap(true, Ordering::AcqRel) {
            return;
        }
        register_bundle_metal_archive(
            manifest_runtime_shaders::BINARY_ARCHIVE_FILE,
            manifest_runtime_shaders::BINARY_ARCHIVE_ARCHS,
        );
        register_bundle_metal_archive(
            framework_runtime_shaders::BINARY_ARCHIVE_FILE,
            framework_runtime_shaders::BINARY_ARCHIVE_ARCHS,
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn find_bundle_metal_archive(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let direct = [
        dir.join(name),
        dir.join("..").join("Resources").join(name),
        dir.join("..").join("..").join(name),
    ];
    if let Some(found) = direct.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    let plugins = std::fs::read_dir(dir.join("PlugIns")).ok()?;
    plugins
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(name))
        .find(|path| path.is_file())
}

/// Clears registered prebuilt Metal binary archives and resets hit/miss counters.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub fn clear_prebuilt_metal_archives() {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        BUNDLED_ARCHIVES_REGISTERED.store(false, Ordering::Release);
        wgpu::hal::metal::clear_prebuilt_binary_archives();
    }
}

pub(crate) fn metal_archive_stats() -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return wgpu::hal::metal::prebuilt_binary_archive_stats();
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    (0, 0)
}

/// Returns `(hits, misses)` for passthrough pipelines against prebuilt Metal
/// binary archives.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
pub fn prebuilt_metal_archive_stats() -> (u64, u64) {
    metal_archive_stats()
}
