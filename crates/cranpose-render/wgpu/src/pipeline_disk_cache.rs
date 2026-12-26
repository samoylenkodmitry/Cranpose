use std::{
    hash::Hasher,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use cranpose_ui_graphics::FxHasher;
use web_time::Instant;

pub use crate::device_pipeline_cache::{DeviceCacheHandle, retain_device_cache};
#[cfg(feature = "test-support")]
pub use crate::pipeline_persist::QuietClock;
pub(crate) use crate::pipeline_persist::{PersistWatcher, note_change, spawn_persist_watcher};
#[cfg(feature = "test-support")]
pub use crate::pipeline_recorder::FirstScreenClock;
use crate::{
    cache_folder::FileStamp,
    pipeline_records::{self, PipelineRecords, Recorded, ShaderPipelineRecord},
};

static WHOLE_READS: AtomicU64 = AtomicU64::new(0);
static PRECOMPILED_MODULES_CREATED: AtomicU64 = AtomicU64::new(0);
static RUNTIME_MODULES_CREATED: AtomicU64 = AtomicU64::new(0);

/// Returns how many precompiled passthrough shader modules this process created.
pub fn precompiled_modules_created() -> u64 {
    PRECOMPILED_MODULES_CREATED.load(Ordering::Relaxed)
}

/// Returns how many WGSL runtime shader modules this process created.
pub fn runtime_modules_created() -> u64 {
    RUNTIME_MODULES_CREATED.load(Ordering::Relaxed)
}

pub(crate) fn note_runtime_module_created() {
    RUNTIME_MODULES_CREATED.fetch_add(1, Ordering::Relaxed);
}

/// How many times this process has read a pipeline cache whole: each load of
/// the cache file and each read of the driver's compiled pipelines for a
/// write. Each read copies the whole cache, megabytes on a desktop GPU, so a
/// count that grows with the windows an app opens names work they repeat.
pub fn whole_reads() -> u64 {
    WHOLE_READS.load(Ordering::Relaxed)
}

pub(crate) fn note_whole_read() {
    WHOLE_READS.fetch_add(1, Ordering::Relaxed);
}

fn disk_cache_enabled() -> bool {
    !cranpose_core::DIAGNOSTICS.pipeline_disk_cache.equals("0")
}

static HOST_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the file the driver's compiled pipelines are kept in between runs.
///
/// This crate renders and does not know where an application may write, so the
/// platform backend passes the path in once, before the first device is
/// created. Without it the cache lives and dies with the process, and every
/// launch pays the driver's compile again. A later call is ignored: the
/// loaded blob and the watcher that writes it back must name one file.
pub fn set_file_path(path: PathBuf) {
    let _ = HOST_FILE.set(path);
}

pub(crate) fn file_path() -> Option<PathBuf> {
    if !disk_cache_enabled() {
        return None;
    }
    match cranpose_core::debug_toggles::debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE") {
        Some(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => HOST_FILE.get().cloned(),
    }
}

pub(crate) const BUILD_KEY_LEN: usize = 8;

// What the last launches left for this one: the driver's compiled
// pipelines, where the device keeps them, and the pipelines those launches
// drew with.
pub(crate) struct Loaded {
    pub(crate) cache: Option<wgpu::PipelineCache>,
    pub(crate) records: Arc<PipelineRecords>,
    // The file as it was when `records` were read.
    pub(crate) seen: Option<FileStamp>,
    pub(crate) build_key: [u8; BUILD_KEY_LEN],
    /// Whether another build wrote the records: an update, whose compiled
    /// pipelines are gone.
    pub(crate) updated: bool,
    pub(crate) first_screen: FirstScreenPipelines,
}

// Whether a launch finds its first screen's pipelines compiled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstScreenPipelines {
    // The driver cache was filled from this build's compiled pipelines, so a
    // recorded pipeline builds from it as a cache hit.
    Cached,
    // A launch of this build on this adapter and driver recorded its pipelines,
    // and the driver or OS keeps what it compiled (backends without a
    // `wgpu::PipelineCache` blob such as iOS Simulator Metal, DX12, and native GL).
    Compiled,
    // A fresh install, cleared data or an update: everything compiles, the
    // stand-ins first, as a driver compiling the rest beside them holds the
    // first frame.
    Cold,
}

impl FirstScreenPipelines {
    // Whether an app-managed driver `wgpu::PipelineCache` blob holds this
    // build's compiled machine code so draws load cache hits on Frame 0.
    pub(crate) fn uses_driver_cache(self) -> bool {
        matches!(self, Self::Cached)
    }
}

pub(crate) fn load(device: &wgpu::Device) -> Loaded {
    let build_key = build_key(&device.adapter_info());
    let path = file_path();
    let seen = path.as_deref().and_then(FileStamp::of);
    let file = path.as_deref().and_then(|path| match std::fs::read(path) {
        Ok(bytes) => {
            note_whole_read();
            Some(bytes)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!("[pipeline-cache] unreadable {path:?}: {error}");
            None
        }
    });
    let contents = file
        .as_deref()
        .and_then(|bytes| current_contents(bytes, build_key));
    let updated = contents
        .as_ref()
        .is_some_and(|contents| !contents.this_build);
    let data = contents
        .as_ref()
        .and_then(|contents| contents.blob)
        .filter(|blob| !blob.is_empty());
    let cache = driver_cache(device, data, file.as_deref(), updated);
    let recorded = contents.as_ref().is_some_and(|contents| {
        contents.this_build && (!contents.first_screen.0.is_empty() || !contents.records.is_empty())
    });
    let first_screen = match cache.as_ref().map(|(_, start)| *start) {
        Some(CacheStart::Loaded) => FirstScreenPipelines::Cached,
        Some(CacheStart::Rejected) => FirstScreenPipelines::Cold,
        Some(CacheStart::Empty) | None if recorded => FirstScreenPipelines::Compiled,
        Some(CacheStart::Empty) | None => FirstScreenPipelines::Cold,
    };
    Loaded {
        first_screen,
        cache: cache.map(|(cache, _)| cache),
        records: Arc::new(contents.map_or_default(Contents::into_records)),
        seen,
        build_key,
        updated,
    }
}

/// Starts the cache file at `path` from `seed`, a cache file an app ships
/// for its fresh installs, unless the file exists. A seed another GPU or
/// driver wrote counts as another build's: its records name what the app
/// draws, but its compiled pipelines are that driver's, so it is written
/// under a build key no build has and loads without them.
pub fn seed(path: &Path, mut bytes: Vec<u8>, same_driver: bool) {
    let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if path.exists() {
        return;
    }
    if !same_driver && let Some(build) = bytes.get_mut(..BUILD_KEY_LEN) {
        build.fill(0);
    }
    match write_atomic(path, &bytes) {
        Ok(()) => log::info!(
            "[pipeline-cache] seeded {} B from the app{}",
            bytes.len(),
            if same_driver { "" } else { ", records only" },
        ),
        Err(error) => log::warn!("[pipeline-cache] seeding {path:?}: {error}"),
    }
}

// What the device's pipeline cache started from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CacheStart {
    // This build's compiled pipelines, which the driver took.
    Loaded,
    // Nothing: the driver refused the compiled pipelines, as it does after an
    // update of the driver or of the OS. They would all compile again.
    Rejected,
    // Nothing: the file held no compiled pipelines of this build.
    Empty,
}

// The device's pipeline cache, filled from `data` when the file had this
// build's and the driver takes them.
fn driver_cache(
    device: &wgpu::Device,
    data: Option<&[u8]>,
    file: Option<&[u8]>,
    updated: bool,
) -> Option<(wgpu::PipelineCache, CacheStart)> {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        log::info!(
            "[pipeline-cache] not offered by {:?}; compiled pipelines persist only as far \
             as the driver's own cache does",
            device.adapter_info().backend
        );
        return None;
    }
    if let Some(data) = data {
        if let Some(cache) = accepted_cache(device, data) {
            log::info!("[pipeline-cache] loaded {} B from disk", data.len());
            return Some((cache, CacheStart::Loaded));
        }
        return Some((empty_cache(device), CacheStart::Rejected));
    }
    match file {
        Some(file) if updated => log::info!(
            "[pipeline-cache] cold: dropped {} B compiled from other shaders",
            file.len()
        ),
        _ => log::info!("[pipeline-cache] cold (no blob on disk)"),
    }
    Some((empty_cache(device), CacheStart::Empty))
}

// The device's pipeline cache filled from `data`, or `None` when the driver
// refuses it: wgpu validates the header it wrote, the driver's version and
// the OS's among it, and an error scope keeps the refusal from the device.
fn accepted_cache(device: &wgpu::Device, data: &[u8]) -> Option<wgpu::PipelineCache> {
    crate::device_error_sentry::validated(device, || {
        // SAFETY: `data` is this build's own `get_data` output, and wgpu
        // validates its header before the driver reads it.
        #[expect(unsafe_code, reason = "wgpu takes the pipeline cache bytes on trust")]
        unsafe {
            device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: Some("cranpose pipeline disk cache"),
                data: Some(data),
                fallback: false,
            })
        }
    })
    .inspect_err(|error| {
        if let Some(error) = error {
            log::info!(
                "[pipeline-cache] cold: the driver refused {} B compiled before an update: {error}",
                data.len()
            );
        }
    })
    .ok()
}

// An empty pipeline cache of the device.
fn empty_cache(device: &wgpu::Device) -> wgpu::PipelineCache {
    // SAFETY: the cache starts from no bytes for the driver to trust.
    #[expect(unsafe_code, reason = "wgpu takes the pipeline cache bytes on trust")]
    unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("cranpose pipeline disk cache"),
            data: None,
            fallback: false,
        })
    }
}

const FILE_LAYOUT: u32 = 4;

// Names what fills a file: its layout, the framework's WGSL sources, the
// code that rewrites and translates them for the driver, and this crate's
// version, which changes with each release of the pipeline layouts and of
// every pipeline key's layout. An app may take the crates between two
// releases, so the version alone does not name that code.
//
// The driver keeps every pipeline of the blob it loads in the cache it saves,
// so a blob kept across shader changes only grows, and the driver holds all
// of it resident. A file under another key loads cold and is replaced.
fn build_key(info: &wgpu::AdapterInfo) -> [u8; BUILD_KEY_LEN] {
    let mut hasher = FxHasher::default();
    hasher.write_u32(FILE_LAYOUT);
    hasher.write_u64(cranpose_ui_graphics::framework_shaders::SOURCES_KEY);
    hasher.write_u64(naga::SOURCE_KEY);
    hasher.write_u64(cranpose_shader_passes::SOURCE_KEY);
    #[cfg(vulkan_spirv_cache)]
    hasher.write_u64(crate::spirv_codegen::SOURCE_KEY);
    hasher.write(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.write_u8(info.backend as u8);
    hasher.write_u32(info.vendor);
    hasher.write_u32(info.device);
    hasher.write(info.name.as_bytes());
    hasher.write_u8(0xff);
    hasher.write(info.driver.as_bytes());
    hasher.write_u8(0xff);
    hasher.write(info.driver_info.as_bytes());
    hasher.finish().to_le_bytes()
}

struct Contents<'a> {
    first_screen: FirstScreenKeys<'a>,
    records: PipelineRecords,
    /// Whether this build wrote the file.
    this_build: bool,
    blob: Option<&'a [u8]>,
}

impl Contents<'_> {
    /// The records, the last first screen's shapes among them.
    fn into_records(self) -> PipelineRecords {
        let mut records = self.records;
        records.from_other_build = !self.this_build;
        // The costs of draws tell the pace of one GPU under one driver.
        if records.from_other_build {
            records.draw_costs.clear();
        }
        records.shapes.splice(
            0..0,
            self.first_screen.map(|key| Recorded {
                entry: key,
                age: 0,
                first_screen: true,
            }),
        );
        records
    }
}

#[derive(Clone)]
struct FirstScreenKeys<'a>(&'a [u8]);

impl Iterator for FirstScreenKeys<'_> {
    type Item = u64;

    fn next(&mut self) -> Option<u64> {
        let (key, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*key))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
}

impl ExactSizeIterator for FirstScreenKeys<'_> {
    fn len(&self) -> usize {
        self.0.len() / 8
    }
}

pub(crate) fn read_records(
    path: &Path,
    expected_build_key: [u8; BUILD_KEY_LEN],
) -> Option<PipelineRecords> {
    let bytes = std::fs::read(path).ok()?;
    current_contents(&bytes, expected_build_key)
        .filter(|contents| contents.this_build)
        .map(Contents::into_records)
}

fn current_contents(file: &[u8], expected_build_key: [u8; BUILD_KEY_LEN]) -> Option<Contents<'_>> {
    let (build, rest) = file.split_first_chunk::<BUILD_KEY_LEN>()?;
    let rest = rest.strip_prefix(crate::render::ShapePipelineKey::DISK_LAYOUT.as_slice())?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let keys_len = usize::try_from(u32::from_le_bytes(*count))
        .ok()?
        .checked_mul(8)?;
    let (keys, rest) = rest.split_at_checked(keys_len)?;
    // The shape keys stand on their own: records that do not decode cost
    // only themselves and the driver blob behind them.
    let (records, blob) = pipeline_records::decode(rest).map_or_else(
        || (PipelineRecords::default(), None),
        |(records, blob)| (records, Some(blob)),
    );
    let this_build = *build == expected_build_key;
    Some(Contents {
        first_screen: FirstScreenKeys(keys),
        records,
        this_build,
        blob: blob.filter(|_| this_build),
    })
}

// The header holding `shapes` (the first screen's ahead of the records) and the
// other records, written ahead of the driver blob without copying the blob.
#[inline(never)]
pub(crate) fn file_header_bytes(
    build_key: [u8; BUILD_KEY_LEN],
    shapes: &[Recorded<u64>],
    shaders: &[Recorded<&ShaderPipelineRecord>],
    fixed: &[Recorded<&str>],
    draw_costs: &[u8],
) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(4096);
    bytes.extend_from_slice(&build_key);
    bytes.extend_from_slice(&crate::render::ShapePipelineKey::DISK_LAYOUT);
    let first_count = shapes.iter().filter(|shape| shape.first_screen).count();
    bytes.extend_from_slice(&u32::try_from(first_count).ok()?.to_le_bytes());
    for shape in shapes.iter().filter(|shape| shape.first_screen) {
        bytes.extend_from_slice(&shape.entry.to_le_bytes());
    }
    let other_shapes: Vec<_> = shapes
        .iter()
        .copied()
        .filter(|shape| !shape.first_screen)
        .collect();
    pipeline_records::encode(&other_shapes, shaders, fixed, draw_costs, &mut bytes)?;
    Some(bytes)
}

pub(crate) static PERSIST_LOCK: Mutex<()> = Mutex::new(());

fn write_file_parts(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    for part in parts {
        file.write_all(part)?;
    }
    Ok(())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_parts(path, &[bytes])
}

pub(crate) fn write_atomic_parts(path: &Path, parts: &[&[u8]]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = crate::kept_pixels_file::unique_temp_path(path);
    if let Err(error) = write_file_parts(&tmp, parts).and_then(|()| std::fs::rename(&tmp, path)) {
        drop(std::fs::remove_file(&tmp));
        return Err(error);
    }
    Ok(())
}

#[cfg(feature = "test-support")]
pub use crate::precompiled_shaders::{
    clear_prebuilt_metal_archives, clear_registered_precompiled_shader_variants,
    prebuilt_metal_archive_stats,
};
#[cfg(feature = "test-support")]
pub use crate::precompiled_stages::clear_registered_precompiled_shader_stages;
pub use crate::{
    precompiled_shaders::{
        register_bundle_metal_archive, register_bundled_metal_archives,
        register_prebuilt_metal_archive, register_precompiled_shader_variant,
        register_precompiled_shader_variants,
    },
    precompiled_stages::{
        clear_external_precompiled_shader_target, fixed_precompiled_modules_created,
        register_precompiled_shader_stage, register_precompiled_shader_stages,
        set_external_precompiled_shader_target,
    },
};

// The words before the first instruction of a SPIR-V module.
pub(crate) const SPIRV_HEADER_WORDS: usize = 5;

pub(crate) fn create_passthrough_shader_module(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    precompiled: &cranpose_ui_graphics::PrecompiledShader,
) -> Option<wgpu::ShaderModule> {
    use std::borrow::Cow;

    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return None;
    }
    let started = Instant::now();
    let desc = match backend {
        wgpu::Backend::Metal => {
            let bytes = precompiled.metallib.as_deref().filter(|b| !b.is_empty())?;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            let label = if precompiled.metal_binary_archive {
                wgpu::hal::metal::PREBUILT_ARCHIVE_SHADER_LABEL
            } else {
                "RuntimeShader Precompiled MetalLib"
            };
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            let label = "RuntimeShader Precompiled MetalLib";
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(label),
                metallib: Some(Cow::Borrowed(bytes)),
                ..Default::default()
            }
        }
        wgpu::Backend::Vulkan => {
            let words = precompiled
                .spirv
                .as_ref()
                .filter(|words| words.holds(SPIRV_HEADER_WORDS))?;
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("RuntimeShader Precompiled SPIR-V"),
                spirv: Some(Cow::Owned(words.to_words())),
                ..Default::default()
            }
        }
        wgpu::Backend::Noop => {
            if let Some(words) = precompiled.spirv.as_ref().filter(|words| words.holds(1)) {
                wgpu::ShaderModuleDescriptorPassthrough {
                    label: Some("RuntimeShader Precompiled Custom Binary"),
                    spirv: Some(Cow::Owned(words.to_words())),
                    ..Default::default()
                }
            } else {
                let wgsl = precompiled.wgsl.as_deref().filter(|s| !s.is_empty())?;
                wgpu::ShaderModuleDescriptorPassthrough {
                    label: Some("RuntimeShader Precompiled Custom WGSL"),
                    wgsl: Some(Cow::Borrowed(wgsl)),
                    ..Default::default()
                }
            }
        }
        _ => return None,
    };
    // SAFETY: `precompiled` bytecode was generated and validated at build time
    // against Cranpose's fixed RuntimeShader bind group layout.
    #[expect(unsafe_code, reason = "wgpu passthrough loads precompiled bytecode")]
    let module = unsafe { device.create_shader_module_passthrough(desc) };
    PRECOMPILED_MODULES_CREATED.fetch_add(1, Ordering::Relaxed);
    log::info!(
        "[module-precompiled] {:x} {:.1}ms on {}",
        precompiled.library_hash,
        started.elapsed().as_secs_f64() * 1000.0,
        std::thread::current().name().unwrap_or("unnamed thread"),
    );
    Some(module)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn create_precompiled_stage_passthrough_module(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    payload: &cranpose_ui_graphics::PrecompiledStagePayload,
) -> Option<wgpu::ShaderModule> {
    use std::borrow::Cow;

    use cranpose_ui_graphics::PrecompiledStagePayload;

    let desc = match (backend, payload) {
        (wgpu::Backend::Metal, PrecompiledStagePayload::MetalLib(bytes)) if !bytes.is_empty() => {
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("Fixed Shader Precompiled MetalLib"),
                metallib: Some(Cow::Borrowed(bytes.as_ref())),
                ..Default::default()
            }
        }
        (wgpu::Backend::Vulkan, PrecompiledStagePayload::BinaryWords(words))
            if words.holds(SPIRV_HEADER_WORDS) =>
        {
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("Fixed Shader Precompiled SPIR-V"),
                spirv: Some(Cow::Owned(words.to_words())),
                ..Default::default()
            }
        }
        (wgpu::Backend::Noop, PrecompiledStagePayload::BinaryWords(words)) if words.holds(1) => {
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("Fixed Shader Precompiled Custom Binary"),
                spirv: Some(Cow::Owned(words.to_words())),
                ..Default::default()
            }
        }
        (wgpu::Backend::Noop, PrecompiledStagePayload::Wgsl(source)) if !source.is_empty() => {
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("Fixed Shader Precompiled Custom WGSL"),
                wgsl: Some(Cow::Borrowed(source.as_ref())),
                ..Default::default()
            }
        }
        _ => return None,
    };
    Some(create_validated_passthrough_module(device, desc))
}

#[cfg(vulkan_spirv_cache)]
pub(crate) fn create_vulkan_spirv_passthrough_module(
    device: &wgpu::Device,
    bytes: &[u8],
) -> Option<wgpu::ShaderModule> {
    if bytes.len() < SPIRV_HEADER_WORDS * 4 || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let desc = wgpu::ShaderModuleDescriptorPassthrough {
        label: Some("Cached Folded SPIR-V Stage"),
        spirv: Some(std::borrow::Cow::Owned(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&chunk| u32::from_le_bytes(chunk))
                .collect(),
        )),
        ..Default::default()
    };
    Some(create_validated_passthrough_module(device, desc))
}

// The options with which `device` writes the SPIR-V of its own modules. They
// depend on its driver: one that guards buffer reads itself
// (`robustBufferAccess2`) gets no code that clamps an index to the length of
// its table. On the Adreno 702 of the Pixel Watch 3 that clamp gave shapes the
// placements of others.
#[cfg(vulkan_spirv_cache)]
pub(crate) fn vulkan_spirv_options(
    device: &wgpu::Device,
) -> Option<naga::back::spv::Options<'static>> {
    #[expect(
        unsafe_code,
        reason = "wgpu tells how a device writes SPIR-V only through as_hal"
    )]
    // SAFETY: only copies options that the device never changes.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let mut options = hal.naga_options().clone();
    // A debug build asks for the names of the source, for a debugger. They
    // would take the room of other stages in the stage file.
    options.flags.remove(naga::back::spv::WriterFlags::DEBUG);
    Some(options)
}

/// Whether the Vulkan driver of `device` guards the reads of buffers, so that
/// its shaders hold no code for that.
#[cfg(all(vulkan_spirv_cache, feature = "test-support"))]
#[doc(hidden)]
pub fn driver_guards_buffer_reads(device: &wgpu::Device) -> bool {
    vulkan_spirv_options(device).is_some_and(|options| {
        options.bounds_check_policies.buffer == naga::proc::BoundsCheckPolicy::Unchecked
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn create_validated_passthrough_module(
    device: &wgpu::Device,
    desc: wgpu::ShaderModuleDescriptorPassthrough<'_>,
) -> wgpu::ShaderModule {
    // SAFETY: callers only pass SPIR-V/metallib/custom bytecode that was
    // validated by naga or compiled offline against Cranpose's pipeline layouts.
    #[expect(unsafe_code, reason = "wgpu passthrough loads precompiled bytecode")]
    unsafe {
        device.create_shader_module_passthrough(desc)
    }
}

pub(crate) fn prebuilt_metal_archive_active(device: &wgpu::Device) -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `device` is an active wgpu Metal device and the HAL guard is
        // only read synchronously within this call.
        #[expect(unsafe_code, reason = "read-only query on the active Metal HAL device")]
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() };
        hal.is_some_and(|dev| wgpu::hal::metal::has_active_prebuilt_binary_archive(&dev))
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = device;
        false
    }
}

pub(crate) fn has_prebuilt_metal_pipeline(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    shader: &cranpose_ui_graphics::RuntimeShader,
    overrides_hash: u64,
    forced_hash: u64,
) -> bool {
    if backend != wgpu::Backend::Metal || forced_hash != 0 {
        return false;
    }
    crate::precompiled_shaders::lookup_precompiled(
        shader.source_hash(),
        overrides_hash,
        shader.precompiled(),
    )
    .is_some_and(|pre| pre.metallib.is_some() && pre.metal_binary_archive)
        && prebuilt_metal_archive_active(device)
}

/// Returns the active Metal GPU architecture name (for example `"applegpu_g17g"`).
#[cfg(feature = "test-support")]
pub fn metal_gpu_architecture(device: &wgpu::Device) -> Option<String> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `device` is an active wgpu Metal device and the HAL guard is
        // only read synchronously within this call.
        #[expect(unsafe_code, reason = "read-only query on the active Metal HAL device")]
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
        wgpu::hal::metal::device_gpu_architecture(&hal)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = device;
        None
    }
}

#[cfg(test)]
#[path = "tests/pipeline_disk_cache_tests.rs"]
mod tests;
