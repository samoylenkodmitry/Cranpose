// The pipeline cache of one device, shared by every renderer on it: the
// windows of a desktop app draw on one device. The cache file loads once,
// one recorder keeps what any of them drew, and one watcher writes the file.
// Each renderer of its own would read the file again, and its watcher would
// write the file with its own records, over the other renderers' records.

use std::sync::{
    Arc, Condvar, Mutex, OnceLock, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

use cranpose_ui_graphics::FxHashMap;

use crate::{
    device_error_sentry::DeviceErrorSentry,
    lazy_resource::LazyGpuResource,
    pipeline_disk_cache::{self, FirstScreenPipelines, Loaded, PersistWatcher},
    pipeline_recorder::PipelineRecorder,
    pipeline_records::PipelineRecords,
    shader_cache::{ModuleFacts, RuntimeShaderModule},
};

pub(crate) type SharedPipelineKey = (u64, u64, u64, wgpu::TextureFormat);

#[derive(Default)]
struct SharedSourceEntry {
    module: Weak<OnceLock<Option<RuntimeShaderModule>>>,
    // Keeps a shared module alive across host drop until registered pipelines settle.
    pending_module: Option<LazyGpuResource<Option<RuntimeShaderModule>>>,
    unsettled_pipelines: usize,
    facts: Option<ModuleFacts>,
}

#[derive(Clone)]
pub(crate) struct SharedPipelineSlot {
    pub(crate) resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
    pub(crate) warm_queued: Arc<AtomicBool>,
}

struct SharedPipelineEntry {
    slot: SharedPipelineSlot,
    settled: bool,
}

// Releases a retained shared module once every registered pipeline for its source settles.
pub(crate) struct PendingModuleGuard {
    shared: Arc<SharedRuntimeShaders>,
    key: SharedPipelineKey,
}

impl PendingModuleGuard {
    pub(crate) fn new(shared: Arc<SharedRuntimeShaders>, key: SharedPipelineKey) -> Self {
        Self { shared, key }
    }
}

impl Drop for PendingModuleGuard {
    fn drop(&mut self) {
        self.shared.release_pending_module_if_settled(self.key);
    }
}

// Releases a cross-renderer warm-up claim if the queued job drops without populating the pipeline.
pub(crate) struct WarmClaimGuard {
    claimed: Arc<AtomicBool>,
    resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
}

impl WarmClaimGuard {
    pub(crate) fn try_acquire(
        claimed: &Arc<AtomicBool>,
        resource: &LazyGpuResource<Option<wgpu::RenderPipeline>>,
    ) -> Option<Self> {
        claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(Self {
            claimed: Arc::clone(claimed),
            resource: resource.clone(),
        })
    }
}

impl Drop for WarmClaimGuard {
    fn drop(&mut self) {
        if self.resource.get().is_none() {
            self.claimed.store(false, Ordering::Release);
        }
    }
}

// Deduplicates runtime shader modules, parsed facts, and pipelines across renderers on one device.
// Lock order: pipelines before sources. Drop removed resources outside both locks.
#[derive(Default)]
pub(crate) struct SharedRuntimeShaders {
    sources: Mutex<FxHashMap<u64, SharedSourceEntry>>,
    precompiled_modules: Mutex<FxHashMap<u64, LazyGpuResource<Option<wgpu::ShaderModule>>>>,
    pipelines: Mutex<FxHashMap<SharedPipelineKey, SharedPipelineEntry>>,
}

impl SharedRuntimeShaders {
    pub(crate) fn module(
        &self,
        source_hash: u64,
        label: &'static str,
    ) -> LazyGpuResource<Option<RuntimeShaderModule>> {
        let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = sources.get(&source_hash) {
            if let Some(pending) = entry.pending_module.as_ref() {
                return pending.clone();
            }
            if let Some(existing) = entry.module.upgrade() {
                return LazyGpuResource::from_shared(label, existing);
            }
        }
        sources.retain(|_, entry| {
            entry.unsettled_pipelines > 0
                || entry.pending_module.is_some()
                || entry.module.strong_count() > 0
                || entry.facts.is_some()
        });
        let resource = LazyGpuResource::new(label);
        sources.entry(source_hash).or_default().module = resource.downgrade();
        resource
    }

    pub(crate) fn retain_module_if_unbuilt(
        &self,
        key: SharedPipelineKey,
        module: &LazyGpuResource<Option<RuntimeShaderModule>>,
    ) {
        if matches!(module.get(), Some(None)) {
            return;
        }
        let replaced = {
            let pipelines = self
                .pipelines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let unbuilt = pipelines
                .get(&key)
                .is_none_or(|entry| !entry.settled && entry.slot.resource.get().is_none());
            let prev = if unbuilt {
                let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
                let entry = sources.entry(key.0).or_default();
                entry.module = module.downgrade();
                let prev = entry.pending_module.replace(module.clone());
                drop(sources);
                prev
            } else {
                None
            };
            drop(pipelines);
            prev
        };
        drop(replaced);
    }

    pub(crate) fn release_pending_module_if_settled(&self, finished: SharedPipelineKey) {
        let dropped = {
            let mut pipelines = self
                .pipelines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let newly_settled = !std::thread::panicking()
                && pipelines
                    .get_mut(&finished)
                    .is_some_and(|entry| !std::mem::replace(&mut entry.settled, true));
            let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
            let prev = sources.get_mut(&finished.0).and_then(|entry| {
                if newly_settled {
                    entry.unsettled_pipelines = entry.unsettled_pipelines.saturating_sub(1);
                }
                (entry.unsettled_pipelines == 0)
                    .then(|| entry.pending_module.take())
                    .flatten()
            });
            drop(sources);
            drop(pipelines);
            prev
        };
        drop(dropped);
    }

    pub(crate) fn facts(&self, source_hash: u64) -> Option<ModuleFacts> {
        let sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        sources.get(&source_hash).and_then(|entry| entry.facts)
    }

    pub(crate) fn record_facts(&self, source_hash: u64, facts: ModuleFacts) {
        let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        sources.entry(source_hash).or_default().facts = Some(facts);
    }

    pub(crate) fn precompiled_module(
        &self,
        lib_key: u64,
        label: &'static str,
    ) -> LazyGpuResource<Option<wgpu::ShaderModule>> {
        let mut modules = self
            .precompiled_modules
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        modules
            .entry(lib_key)
            .or_insert_with(|| LazyGpuResource::new(label))
            .clone()
    }

    pub(crate) fn pipeline(&self, key: SharedPipelineKey) -> SharedPipelineSlot {
        let mut pipelines = self
            .pipelines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut inserted = false;
        let slot = pipelines
            .entry(key)
            .or_insert_with(|| {
                inserted = true;
                SharedPipelineEntry {
                    slot: SharedPipelineSlot {
                        resource: LazyGpuResource::new("runtime-shader"),
                        warm_queued: Arc::new(AtomicBool::new(false)),
                    },
                    settled: false,
                }
            })
            .slot
            .clone();
        if inserted {
            let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
            sources.entry(key.0).or_default().unsettled_pipelines += 1;
            drop(sources);
        }
        drop(pipelines);
        slot
    }

    pub(crate) fn is_ready(&self, key: SharedPipelineKey) -> bool {
        let resource = {
            let pipelines = self
                .pipelines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            pipelines.get(&key).map(|entry| entry.slot.resource.clone())
        };
        resource.is_some_and(|slot| {
            slot.get()
                .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
        })
    }
}

struct DeviceCachePin {
    device: Weak<wgpu::Device>,
    cache: OnceLock<Arc<DevicePipelineCache>>,
}

static PINS: Mutex<Vec<Weak<DeviceCachePin>>> = Mutex::new(Vec::new());

/// Keeps a shared device pipeline cache and its loss listener alive across host transitions.
pub struct DeviceCacheHandle {
    _pin: Arc<DeviceCachePin>,
    _sentry: Arc<DeviceErrorSentry>,
    _loss_guard: crate::DeviceLostHandler,
}

/// Pins the in-memory pipeline cache of `device` and calls `on_lost` when `device` is lost.
///
/// Defers disk cache I/O and driver cache creation until the first renderer on `device`
/// opens the cache, so the UI thread does not wait on the disk or the driver at startup.
pub fn retain_device_cache(
    device: &Arc<wgpu::Device>,
    on_lost: impl Fn() + Send + Sync + 'static,
) -> DeviceCacheHandle {
    let pin = Arc::new(DeviceCachePin {
        device: Arc::downgrade(device),
        cache: OnceLock::new(),
    });
    {
        let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = DevicePipelineCache::find_live(&mut live, device) {
            pin.cache.get_or_init(|| existing);
        } else {
            let mut pins = PINS.lock().unwrap_or_else(PoisonError::into_inner);
            pins.retain(|entry| entry.strong_count() > 0);
            pins.push(Arc::downgrade(&pin));
        }
    }
    let loss_guard: crate::DeviceLostHandler = Arc::new(on_lost);
    let sentry = DeviceErrorSentry::watching(device, Some(Arc::clone(&loss_guard)));
    DeviceCacheHandle {
        _pin: pin,
        _sentry: sentry,
        _loss_guard: loss_guard,
    }
}

pub(crate) struct DevicePipelineCache {
    // Held so the cache of a lost device is never taken for its successor's.
    device: Arc<wgpu::Device>,
    pub(crate) cache: Option<wgpu::PipelineCache>,
    pub(crate) records: Arc<PipelineRecords>,
    pub(crate) updated: bool,
    pub(crate) first_screen: FirstScreenPipelines,
    pub(crate) recorder: PipelineRecorder,
    pub(crate) runtime_shaders: Arc<SharedRuntimeShaders>,
    pub(crate) device_pipelines: Arc<crate::shared_device_pipelines::SharedDevicePipelines>,
    // Keeps the weak entry in `spirv_disk_cache` alive for this device even without a persist watcher.
    #[cfg(vulkan_spirv_cache)]
    _spirv_cache: Option<Arc<crate::spirv_disk_cache::SpirvStageCache>>,
    watcher: Option<PersistWatcher>,
}

// The caches of the devices that renderers draw on now.
static LIVE: Mutex<Vec<Weak<DevicePipelineCache>>> = Mutex::new(Vec::new());
// Serializes cold disk-cache reads when two hosts initialize the same device
// concurrently without keeping a `MutexGuard` locked across disk I/O or driver
// validation callbacks.
static LOAD_STATE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

struct LoadClaim;

impl LoadClaim {
    fn acquire() -> Self {
        let (lock, ready) = &LOAD_STATE;
        let mut loading = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while *loading {
            loading = ready.wait(loading).unwrap_or_else(PoisonError::into_inner);
        }
        *loading = true;
        Self
    }
}

impl Drop for LoadClaim {
    fn drop(&mut self) {
        let (lock, ready) = &LOAD_STATE;
        let mut loading = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *loading = false;
        drop(loading);
        ready.notify_one();
    }
}

impl DevicePipelineCache {
    fn find_live(live: &mut Vec<Weak<Self>>, device: &Arc<wgpu::Device>) -> Option<Arc<Self>> {
        live.retain(|cache| cache.strong_count() > 0);
        live.iter()
            .filter_map(Weak::upgrade)
            .find(|cache| Arc::ptr_eq(&cache.device, device))
    }

    // The cache of `device`, loaded from the cache file for the first
    // renderer on it and kept while any renderer on it lives.
    pub(crate) fn of(device: &Arc<wgpu::Device>) -> Arc<Self> {
        {
            let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cache) = Self::find_live(&mut live, device) {
                return cache;
            }
        }
        let _loading = LoadClaim::acquire();
        {
            let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cache) = Self::find_live(&mut live, device) {
                return cache;
            }
        }
        let Loaded {
            cache,
            records,
            seen,
            build_key,
            updated,
            first_screen,
        } = pipeline_disk_cache::load(device);
        #[cfg(vulkan_spirv_cache)]
        let spirv_cache = crate::spirv_disk_cache::SpirvStageCache::load(device, build_key);
        let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cache) = Self::find_live(&mut live, device) {
            return cache;
        }
        let recorder = PipelineRecorder::default();
        recorder.drawn().draw_costs.clone_from(&records.draw_costs);
        let watcher = pipeline_disk_cache::spawn_persist_watcher(
            cache.clone(),
            #[cfg(vulkan_spirv_cache)]
            spirv_cache.clone(),
            (Arc::clone(&records), seen),
            recorder.clone(),
            build_key,
        );
        let shared = Arc::new(Self {
            device: Arc::clone(device),
            cache,
            records,
            updated,
            first_screen,
            recorder,
            runtime_shaders: Arc::default(),
            device_pipelines: Arc::default(),
            #[cfg(vulkan_spirv_cache)]
            _spirv_cache: spirv_cache,
            watcher,
        });
        live.push(Arc::downgrade(&shared));
        drop(live);
        let mut pins = PINS.lock().unwrap_or_else(PoisonError::into_inner);
        pins.retain(|entry| {
            let Some(pin) = entry.upgrade() else {
                return false;
            };
            if pin
                .device
                .upgrade()
                .is_some_and(|pinned| Arc::ptr_eq(&pinned, device))
            {
                pin.cache.get_or_init(|| Arc::clone(&shared));
                return false;
            }
            true
        });
        shared
    }

    // Whether a file keeps the cache: a watcher writes what changes.
    pub(crate) fn has_watcher(&self) -> bool {
        self.watcher.is_some()
    }
}
