// Persists runtime-folded SPIR-V stage bytecode for Vulkan in a cache file
// separate from the driver's `VkPipelineCache` blob and recorded pipeline plans.
// Compiled only on targets with `vulkan_spirv_cache` (Linux and Android).

use std::{
    fs::{File, TryLockError},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use web_time::Instant;

use crate::{
    folded_stage_cache::{StageKey, fnv1a_bytes},
    pipeline_disk_cache::{
        BUILD_KEY_LEN, PERSIST_LOCK, create_vulkan_spirv_passthrough_module, file_path,
        write_atomic,
    },
    spirv_codegen::{compile_naga_to_spirv, valid_spirv_bytes},
};

const MAGIC: [u8; 4] = *b"CSPV";
const VERSION: u32 = 3;
const NAME_LEN: usize = 8 + BUILD_KEY_LEN;
const CHECKSUM_LEN: usize = 8;
const HEADER_LEN: usize = NAME_LEN + CHECKSUM_LEN;
const STAGE_HEAD_LEN: usize = 41;
// Every screen of the demo app together leaves 0.6 MB. The stages also stay
// in memory, so the limits bound both.
const MAX_STAGES: usize = 256;
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;

static SPIRV_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static LIVE_CACHES: Mutex<Vec<Weak<SpirvStageCache>>> = Mutex::new(Vec::new());

pub(crate) fn cache_path_for(pipeline_cache_path: &Path) -> PathBuf {
    let mut name = pipeline_cache_path
        .file_name()
        .map_or_default(std::ffi::OsStr::to_os_string);
    if let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".bin")) {
        let mut replaced = std::ffi::OsString::from(stem);
        replaced.push(".spv.bin");
        name = replaced;
    } else {
        name.push(".spv.bin");
    }
    pipeline_cache_path.with_file_name(name)
}

// A folded stage as the file keeps it.
#[derive(Clone)]
struct StoredStage {
    source_hash: u64,
    key: StageKey,
    entry: Box<str>,
    spirv: Arc<[u8]>,
}

impl StoredStage {
    fn is(&self, source_hash: u64, key: StageKey, entry: &str) -> bool {
        self.source_hash == source_hash && self.key == key && self.entry.as_ref() == entry
    }

    fn same_as(&self, other: &Self) -> bool {
        self.is(other.source_hash, other.key, &other.entry)
    }

    fn file_bytes(&self) -> usize {
        STAGE_HEAD_LEN + self.entry.len() + self.spirv.len()
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.source_hash.to_le_bytes());
        out.extend_from_slice(&self.key.overrides_hash.to_le_bytes());
        out.extend_from_slice(&self.key.bindings.to_le_bytes());
        out.extend_from_slice(&(self.entry.len() as u64).to_le_bytes());
        out.extend_from_slice(&(self.spirv.len() as u64).to_le_bytes());
        out.push(self.key.stage);
        out.extend_from_slice(self.entry.as_bytes());
        out.extend_from_slice(&self.spirv);
    }

    // The first stage of `rest`, which then starts behind it.
    fn read(rest: &mut &[u8]) -> Option<Self> {
        let source_hash = u64::from_le_bytes(read_array(rest)?);
        let overrides_hash = u64::from_le_bytes(read_array(rest)?);
        let bindings = u64::from_le_bytes(read_array(rest)?);
        let entry_len = usize::try_from(u64::from_le_bytes(read_array(rest)?)).ok()?;
        let spirv_len = usize::try_from(u64::from_le_bytes(read_array(rest)?)).ok()?;
        let [stage] = read_array(rest)?;
        let entry = std::str::from_utf8(rest.split_off(..entry_len)?).ok()?;
        let spirv = rest.split_off(..spirv_len)?;
        valid_spirv_bytes(spirv).then(|| Self {
            source_hash,
            key: StageKey {
                stage,
                entry_hash: fnv1a_bytes(entry.as_bytes()),
                overrides_hash,
                bindings,
            },
            entry: entry.into(),
            spirv: Arc::from(spirv),
        })
    }
}

fn read_array<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (array, behind) = rest.split_first_chunk::<N>()?;
    *rest = behind;
    Some(*array)
}

// Stages in the order in which they are worth keeping: those this process
// used, in the order of their first use, so that a first screen's lead; then
// those of the launches before it, as the file had them.
#[derive(Default)]
struct Stages {
    list: Vec<StoredStage>,
    used: usize,
    bytes: usize,
}

impl Stages {
    fn fits(&self, stage: &StoredStage) -> bool {
        self.list.len() < MAX_STAGES
            && HEADER_LEN + self.bytes + stage.file_bytes() <= MAX_FILE_BYTES
    }

    fn append(&mut self, stage: StoredStage) {
        self.bytes += stage.file_bytes();
        self.list.push(stage);
    }

    // Finds a stage and notes that this process uses it.
    fn take_up(&mut self, source_hash: u64, key: StageKey, entry: &str) -> Option<Arc<[u8]>> {
        let found = self
            .list
            .iter()
            .position(|stage| stage.is(source_hash, key, entry))?;
        if found >= self.used {
            self.list[self.used..=found].rotate_right(1);
            self.used += 1;
            return Some(Arc::clone(&self.list[self.used - 1].spirv));
        }
        Some(Arc::clone(&self.list[found].spirv))
    }

    // Adds a stage this process made, in place of stages it did not use, the
    // oldest first. Whether there was room.
    fn add(&mut self, stage: StoredStage) -> bool {
        if self.list.iter().any(|kept| kept.same_as(&stage)) {
            return false;
        }
        while !self.fits(&stage) {
            if self.list.len() == self.used {
                return false;
            }
            if let Some(oldest) = self.list.pop() {
                self.bytes -= oldest.file_bytes();
            }
        }
        self.bytes += stage.file_bytes();
        self.list.insert(self.used, stage);
        self.used += 1;
        true
    }

    // What the file is to hold: the stages this process used, then those of
    // `file`, which another process may have written since this one read it.
    fn merged(&self, file: Self) -> Self {
        let mut merged = Self::default();
        let others = file.list.into_iter();
        for stage in self.list[..self.used].iter().cloned().chain(others) {
            if merged.fits(&stage) && !merged.list.iter().any(|kept| kept.same_as(&stage)) {
                merged.append(stage);
            }
        }
        merged
    }

    fn parse(mut payload: &[u8]) -> Option<Self> {
        let mut stages = Self::default();
        while !payload.is_empty() {
            let stage = StoredStage::read(&mut payload)?;
            if !stages.fits(&stage) {
                return None;
            }
            stages.append(stage);
        }
        Some(stages)
    }

    fn to_file(&self, build_key: [u8; BUILD_KEY_LEN]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.bytes);
        out.extend_from_slice(&header(build_key));
        out.extend_from_slice(&[0; CHECKSUM_LEN]);
        for stage in &self.list {
            stage.write(&mut out);
        }
        let checksum = fnv1a_bytes(&out[HEADER_LEN..]);
        out[NAME_LEN..HEADER_LEN].copy_from_slice(&checksum.to_le_bytes());
        out
    }
}

fn header(build_key: [u8; BUILD_KEY_LEN]) -> [u8; NAME_LEN] {
    let mut name = [0; NAME_LEN];
    name[..4].copy_from_slice(&MAGIC);
    name[4..8].copy_from_slice(&VERSION.to_le_bytes());
    name[8..].copy_from_slice(&build_key);
    name
}

// The stages that this build's code wrote to `path`. A file of other code or
// past the size limit is left unread.
fn read_file(path: &Path, build_key: [u8; BUILD_KEY_LEN]) -> Option<Stages> {
    let mut file = File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    let mut name = [0; NAME_LEN];
    let mut checksum = [0; CHECKSUM_LEN];
    if len > MAX_FILE_BYTES
        || file.read_exact(&mut name).is_err()
        || name != header(build_key)
        || file.read_exact(&mut checksum).is_err()
    {
        log::info!("[spirv-cache] ignored {len} B that this build cannot use");
        return None;
    }
    let mut payload = Vec::with_capacity(len.saturating_sub(HEADER_LEN));
    file.take((MAX_FILE_BYTES - HEADER_LEN) as u64)
        .read_to_end(&mut payload)
        .ok()?;
    let stages = (fnv1a_bytes(&payload) == u64::from_le_bytes(checksum))
        .then(|| Stages::parse(&payload))
        .flatten();
    match &stages {
        Some(stages) => log::info!(
            "[spirv-cache] loaded {len} B ({} stages) from disk",
            stages.list.len()
        ),
        None => log::info!("[spirv-cache] ignored {len} damaged B"),
    }
    stages
}

// Another process of the app holds the folder of the stage file.
pub(crate) struct FolderBusy;

// Keeps other processes from the folder's stage file until the lock drops. It
// never waits for one: the system may have frozen a process that holds it.
// Where files take no locks, the file is written without one.
fn lock_folder(folder: &Path) -> std::io::Result<Result<File, FolderBusy>> {
    std::fs::create_dir_all(folder)?;
    let folder = File::open(folder)?;
    match folder.try_lock() {
        Err(TryLockError::WouldBlock) => Ok(Err(FolderBusy)),
        Ok(()) | Err(TryLockError::Error(_)) => Ok(Ok(folder)),
    }
}

pub(crate) struct SpirvStageCache {
    device: wgpu::Device,
    path: PathBuf,
    build_key: [u8; BUILD_KEY_LEN],
    stages: Mutex<Stages>,
    dirty: AtomicBool,
}

impl SpirvStageCache {
    pub(crate) fn load(device: &wgpu::Device, build_key: [u8; BUILD_KEY_LEN]) -> Option<Arc<Self>> {
        if device.adapter_info().backend != wgpu::Backend::Vulkan
            || !device
                .features()
                .contains(wgpu::Features::PASSTHROUGH_SHADERS)
        {
            return None;
        }
        let path = cache_path_for(&file_path()?);
        let stages = read_file(&path, build_key).unwrap_or_default();
        let cache = Arc::new(Self {
            device: device.clone(),
            path,
            build_key,
            stages: Mutex::new(stages),
            dirty: AtomicBool::new(false),
        });
        let mut live = LIVE_CACHES.lock().unwrap_or_else(PoisonError::into_inner);
        live.retain(|entry| entry.strong_count() > 0);
        live.push(Arc::downgrade(&cache));
        drop(live);
        Some(cache)
    }

    pub(crate) fn for_device(device: &wgpu::Device) -> Option<Arc<Self>> {
        let mut live = LIVE_CACHES.lock().unwrap_or_else(PoisonError::into_inner);
        live.retain(|entry| entry.strong_count() > 0);
        live.iter()
            .filter_map(Weak::upgrade)
            .find(|entry| entry.device == *device)
    }

    pub(crate) fn lookup_module(
        &self,
        source_hash: u64,
        key: StageKey,
        entry: &str,
    ) -> Option<wgpu::ShaderModule> {
        let bytes = {
            let mut stages = self.stages.lock().unwrap_or_else(PoisonError::into_inner);
            stages.take_up(source_hash, key, entry)
        }?;
        let module = create_vulkan_spirv_passthrough_module(&self.device, &bytes)?;
        SPIRV_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
        Some(module)
    }

    pub(crate) fn compile_and_store(
        &self,
        (source_hash, key): (u64, StageKey),
        (stage, entry): (naga::ShaderStage, &str),
        module: &naga::Module,
        binding_map: naga::back::spv::BindingMap,
    ) -> Option<wgpu::ShaderModule> {
        let bytes = compile_naga_to_spirv(module, stage, entry, binding_map)?;
        let shader = create_vulkan_spirv_passthrough_module(&self.device, &bytes)?;
        let stage = StoredStage {
            source_hash,
            key,
            entry: entry.into(),
            spirv: Arc::from(bytes),
        };
        let added = {
            let mut stages = self.stages.lock().unwrap_or_else(PoisonError::into_inner);
            stages.add(stage)
        };
        if added {
            self.dirty.store(true, Ordering::Release);
            crate::pipeline_persist::note_change();
        }
        Some(shader)
    }

    // Adds this process's new stages to the file, unless another process
    // holds the folder: they then wait for the next call.
    pub(crate) fn persist_if_dirty(&self) -> Result<(), FolderBusy> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let persisted = self.persist();
        if !matches!(persisted, Ok(Ok(()))) {
            self.dirty.store(true, Ordering::Release);
        }
        persisted.unwrap_or_else(|error| {
            log::warn!("[spirv-cache] write {:?}: {error}", self.path);
            Ok(())
        })
    }

    fn persist(&self) -> std::io::Result<Result<(), FolderBusy>> {
        let started = Instant::now();
        let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = self.path.parent().unwrap_or_else(|| Path::new("."));
        let _folder = match lock_folder(folder)? {
            Ok(folder) => folder,
            Err(busy) => return Ok(Err(busy)),
        };
        let file = read_file(&self.path, self.build_key).unwrap_or_default();
        let merged = {
            let stages = self.stages.lock().unwrap_or_else(PoisonError::into_inner);
            stages.merged(file)
        };
        let bytes = merged.to_file(self.build_key);
        write_atomic(&self.path, &bytes)?;
        log::info!(
            "[spirv-cache] persisted {} B ({} stages) in {:.1} ms",
            bytes.len(),
            merged.list.len(),
            crate::render::instant_ms(started, Instant::now()),
        );
        Ok(Ok(()))
    }
}

/// Returns how many folded Vulkan shader stages this process loaded from the
/// persisted SPIR-V stage cache without invoking runtime WGSL parsing or folding.
pub fn spirv_cache_hits() -> u64 {
    SPIRV_CACHE_HITS.load(Ordering::Relaxed)
}
