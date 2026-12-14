// Runtime loading and registration of build-time precompiled general shader
// stages (`.metallib` / SPIR-V / external backend binaries / WebGPU folded
// WGSL) keyed by `(source_hash, overrides_hash, entry, compiler_id, target)`.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, Weak};
use std::{
    borrow::Cow,
    sync::{
        Arc, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

#[cfg(any(target_os = "macos", target_os = "ios"))]
use cranpose_ui_graphics::PRECOMPILED_COMPILER_NAGA_MSL;
#[cfg(all(target_os = "ios", not(target_env = "sim")))]
use cranpose_ui_graphics::PRECOMPILED_TARGET_IOS_METAL;
#[cfg(all(target_os = "ios", target_env = "sim"))]
use cranpose_ui_graphics::PRECOMPILED_TARGET_IOS_SIM_METAL;
#[cfg(target_os = "macos")]
use cranpose_ui_graphics::PRECOMPILED_TARGET_MACOS_METAL;
use cranpose_ui_graphics::{
    FxHashMap, PRECOMPILED_COMPILER_NAGA_SPV, PRECOMPILED_COMPILER_NAGA_WGSL,
    PRECOMPILED_TARGET_VULKAN_SPIRV, PRECOMPILED_TARGET_WEB_WGSL, PrecompiledStage,
    PrecompiledStageKey, PrecompiledStagePayload,
};
#[cfg(not(target_arch = "wasm32"))]
use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use crate::lazy_resource::LazyGpuResource;

mod framework_fixed_shaders {
    include!(concat!(env!("OUT_DIR"), "/framework_fixed_shaders.rs"));
}

mod manifest_fixed_shaders {
    include!(concat!(env!("OUT_DIR"), "/manifest_fixed_shaders.rs"));
}

type StageBucket = Vec<(PrecompiledStageKey, Arc<PrecompiledStage>)>;
type RegisteredStageMap = FxHashMap<(u64, u64), StageBucket>;
type ExternalTargetPair = (Cow<'static, str>, Cow<'static, str>);

static REGISTERED_STAGES: OnceLock<RwLock<RegisteredStageMap>> = OnceLock::new();
static REGISTERED_STAGE_COUNT: AtomicUsize = AtomicUsize::new(0);
static EXTERNAL_TARGET: OnceLock<RwLock<Option<ExternalTargetPair>>> = OnceLock::new();
static FIXED_PRECOMPILED_MODULES_CREATED: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_arch = "wasm32"))]
static HAS_CACHED_MODULES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn registered_stages() -> &'static RwLock<RegisteredStageMap> {
    REGISTERED_STAGES.get_or_init(|| RwLock::new(FxHashMap::default()))
}

fn external_target_lock() -> &'static RwLock<Option<ExternalTargetPair>> {
    EXTERNAL_TARGET.get_or_init(|| RwLock::new(None))
}

/// Returns how many precompiled fixed/general passthrough shader modules this
/// process created.
pub fn fixed_precompiled_modules_created() -> u64 {
    FIXED_PRECOMPILED_MODULES_CREATED.load(Ordering::Relaxed)
}

/// Registers a single precompiled shader stage keyed by
/// `(source_hash, overrides_hash, entry, compiler_id, target)`.
///
/// Registered stages take priority over built-in framework stages so apps and
/// external backends can supply architecture-matched precompiled binaries.
pub fn register_precompiled_shader_stage(key: PrecompiledStageKey, stage: PrecompiledStage) {
    let mut map = registered_stages()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    insert_stage(&mut map, key, Arc::new(stage));
    REGISTERED_STAGE_COUNT.store(stage_count(&map), Ordering::Release);
}

/// Registers a batch of precompiled shader stages produced by
/// `cranpose-shader-precompile`'s generated `precompiled_stages()` helper or
/// `cranpose_shader_precompile::ShaderModuleBundle::compile_with_external`.
pub fn register_precompiled_shader_stages(
    stages: impl IntoIterator<Item = (PrecompiledStageKey, PrecompiledStage)>,
) {
    let mut map = registered_stages()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    for (key, stage) in stages {
        insert_stage(&mut map, key, Arc::new(stage));
    }
    REGISTERED_STAGE_COUNT.store(stage_count(&map), Ordering::Release);
}

/// Selects the active `(compiler_id, target)` pair matched when dispatching
/// precompiled stages on external/custom `wgpu::Backend::Noop` devices.
pub fn set_external_precompiled_shader_target(
    compiler_id: impl Into<Cow<'static, str>>,
    target: impl Into<Cow<'static, str>>,
) {
    let mut active = external_target_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *active = Some((compiler_id.into(), target.into()));
}

/// Clears the active external `(compiler_id, target)` selection.
pub fn clear_external_precompiled_shader_target() {
    let mut active = external_target_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    *active = None;
}

/// Clears app-registered precompiled shader stages.
#[cfg(feature = "test-support")]
pub fn clear_registered_precompiled_shader_stages() {
    let mut map = registered_stages()
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    map.clear();
    drop(map);
    REGISTERED_STAGE_COUNT.store(0, Ordering::Release);
}

fn insert_stage(
    map: &mut RegisteredStageMap,
    key: PrecompiledStageKey,
    stage: Arc<PrecompiledStage>,
) {
    let bucket = map
        .entry((key.source_hash, key.overrides_hash))
        .or_default();
    if let Some((_, existing)) = bucket
        .iter_mut()
        .find(|(existing_key, _)| *existing_key == key)
    {
        *existing = stage;
    } else {
        bucket.push((key, stage));
    }
}

fn stage_count(map: &RegisteredStageMap) -> usize {
    map.values().map(Vec::len).sum()
}

pub(crate) fn has_registered_stages() -> bool {
    REGISTERED_STAGE_COUNT.load(Ordering::Acquire) > 0
}

fn active_target(backend: wgpu::Backend) -> Option<ExternalTargetPair> {
    match backend {
        wgpu::Backend::Vulkan => Some((
            Cow::Borrowed(PRECOMPILED_COMPILER_NAGA_SPV),
            Cow::Borrowed(PRECOMPILED_TARGET_VULKAN_SPIRV),
        )),
        #[cfg(target_os = "macos")]
        wgpu::Backend::Metal => Some((
            Cow::Borrowed(PRECOMPILED_COMPILER_NAGA_MSL),
            Cow::Borrowed(PRECOMPILED_TARGET_MACOS_METAL),
        )),
        #[cfg(all(target_os = "ios", target_env = "sim"))]
        wgpu::Backend::Metal => Some((
            Cow::Borrowed(PRECOMPILED_COMPILER_NAGA_MSL),
            Cow::Borrowed(PRECOMPILED_TARGET_IOS_SIM_METAL),
        )),
        #[cfg(all(target_os = "ios", not(target_env = "sim")))]
        wgpu::Backend::Metal => Some((
            Cow::Borrowed(PRECOMPILED_COMPILER_NAGA_MSL),
            Cow::Borrowed(PRECOMPILED_TARGET_IOS_METAL),
        )),
        wgpu::Backend::BrowserWebGpu => Some((
            Cow::Borrowed(PRECOMPILED_COMPILER_NAGA_WGSL),
            Cow::Borrowed(PRECOMPILED_TARGET_WEB_WGSL),
        )),
        wgpu::Backend::Noop => external_target_lock()
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
        _ => None,
    }
}

pub(crate) fn lookup_precompiled_stage(
    backend: wgpu::Backend,
    source_hash: u64,
    overrides_hash: u64,
    entry: &str,
) -> Option<Arc<PrecompiledStage>> {
    if overrides_hash != 0 && cranpose_core::DIAGNOSTICS.no_shader_fold.equals("1") {
        return None;
    }
    let (compiler_id, target) = active_target(backend)?;
    if has_registered_stages() {
        let map = registered_stages()
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(bucket) = map.get(&(source_hash, overrides_hash))
            && let Some((_, stage)) = bucket.iter().find(|(key, _)| {
                key.entry.as_ref() == entry
                    && key.compiler_id.as_ref() == compiler_id.as_ref()
                    && key.target.as_ref() == target.as_ref()
            })
        {
            return Some(Arc::clone(stage));
        }
    }
    if let Some(stage) = manifest_fixed_shaders::precompiled_stage(
        source_hash,
        overrides_hash,
        entry,
        compiler_id.as_ref(),
        target.as_ref(),
    ) {
        return Some(Arc::new(stage));
    }
    framework_fixed_shaders::precompiled_stage(
        source_hash,
        overrides_hash,
        entry,
        compiler_id.as_ref(),
        target.as_ref(),
    )
    .map(Arc::new)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct DeviceFixedModules {
    device: wgpu::Device,
    modules: Mutex<FxHashMap<u64, LazyGpuResource<Option<wgpu::ShaderModule>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
static LIVE_DEVICE_MODULES: Mutex<Vec<Weak<DeviceFixedModules>>> = Mutex::new(Vec::new());

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_cached_modules() -> bool {
    HAS_CACHED_MODULES.load(Ordering::Acquire)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_cached_modules() {
    HAS_CACHED_MODULES.store(false, Ordering::SeqCst);
    let devices: Vec<Arc<DeviceFixedModules>> = {
        let mut live = LIVE_DEVICE_MODULES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        live.retain(|entry| entry.strong_count() > 0);
        live.iter().filter_map(Weak::upgrade).collect()
    };
    for device_modules in devices {
        let cleared = {
            let mut modules = device_modules
                .modules
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *modules)
        };
        drop(cleared);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl DeviceFixedModules {
    pub(crate) fn of(device: &wgpu::Device) -> Arc<Self> {
        let mut live = LIVE_DEVICE_MODULES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        live.retain(|entry| entry.strong_count() > 0);
        if let Some(existing) = live
            .iter()
            .filter_map(Weak::upgrade)
            .find(|entry| entry.device == *device)
        {
            return existing;
        }
        let created = Arc::new(Self {
            device: device.clone(),
            modules: Mutex::new(FxHashMap::default()),
        });
        live.push(Arc::downgrade(&created));
        created
    }

    pub(crate) fn module(
        &self,
        backend: wgpu::Backend,
        stage: &PrecompiledStage,
    ) -> Option<wgpu::ShaderModule> {
        if !payload_matches_native_device(&self.device, backend, &stage.payload) {
            return None;
        }
        // Multiple fixed Metal shaders share one linked `.metallib` archive, so
        // cache the `MTLLibrary` across a compile burst and drop it when idle.
        // Per-module SPIR-V / external payloads stay transient so driver shader
        // module handles release as soon as the pipeline finishes building.
        if backend != wgpu::Backend::Metal {
            return create_stage_passthrough_module(&self.device, backend, stage);
        }
        let slot = {
            let mut modules = self.modules.lock().unwrap_or_else(PoisonError::into_inner);
            modules
                .entry(stage.library_hash)
                .or_insert_with(|| LazyGpuResource::new("precompiled-fixed-stage"))
                .clone()
        };
        let module = slot
            .get_or_init(backend, || {
                create_stage_passthrough_module(&self.device, backend, stage)
            })
            .clone();
        if module.is_some() {
            HAS_CACHED_MODULES.store(true, Ordering::Release);
        }
        module
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn payload_matches_native_device(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    payload: &PrecompiledStagePayload,
) -> bool {
    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return false;
    }
    match (backend, payload) {
        (wgpu::Backend::Metal, PrecompiledStagePayload::MetalLib(bytes)) => !bytes.is_empty(),
        (wgpu::Backend::Vulkan, PrecompiledStagePayload::BinaryWords(bytes)) => {
            bytes.len() >= 20 && bytes.len().is_multiple_of(4)
        }
        (wgpu::Backend::Noop, PrecompiledStagePayload::BinaryWords(bytes)) => {
            !bytes.is_empty() && bytes.len().is_multiple_of(4)
        }
        (wgpu::Backend::Noop, PrecompiledStagePayload::Wgsl(source)) => !source.is_empty(),
        _ => false,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn create_stage_passthrough_module(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    stage: &PrecompiledStage,
) -> Option<wgpu::ShaderModule> {
    let started = Instant::now();
    let module = crate::pipeline_disk_cache::create_precompiled_stage_passthrough_module(
        device,
        backend,
        &stage.payload,
    )?;
    FIXED_PRECOMPILED_MODULES_CREATED.fetch_add(1, Ordering::Relaxed);
    log::info!(
        "[fixed-module-precompiled] {:x} {:.1}ms on {}",
        stage.library_hash,
        started.elapsed().as_secs_f64() * 1000.0,
        std::thread::current().name().unwrap_or("unnamed thread"),
    );
    Some(module)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn create_webgpu_stage_module(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    stage: &PrecompiledStage,
) -> Option<wgpu::ShaderModule> {
    if backend != wgpu::Backend::BrowserWebGpu {
        return None;
    }
    let PrecompiledStagePayload::Wgsl(source) = &stage.payload else {
        return None;
    };
    if source.is_empty() {
        return None;
    }
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Fixed Shader Pre-Folded WGSL"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source.as_ref())),
    });
    FIXED_PRECOMPILED_MODULES_CREATED.fetch_add(1, Ordering::Relaxed);
    Some(module)
}
