// Persists runtime-folded SPIR-V stage bytecode for Vulkan in a cache file
// separate from the driver's `VkPipelineCache` blob and recorded pipeline plans.
// Compiled only on targets with `vulkan_spirv_cache` (Linux and Android).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use web_time::Instant;

use crate::{
    folded_stage_cache::{fnv1a_bytes, stage_key_tag as stage_tag},
    pipeline_disk_cache::{
        BUILD_KEY_LEN, PERSIST_LOCK, create_vulkan_spirv_passthrough_module, file_path,
        write_atomic_parts,
    },
    spirv_codegen::{compile_naga_to_spirv, valid_spirv_bytes},
};

const MAGIC: [u8; 4] = *b"CSPV";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 24;
const MAX_ENTRIES: usize = 256;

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct StageLookupKey {
    source_hash: u64,
    stage: u8,
    overrides_hash: u64,
    entry_hash: u64,
}

impl StageLookupKey {
    fn new(source_hash: u64, stage: u8, entry: &str, overrides_hash: u64) -> Self {
        Self {
            source_hash,
            stage,
            overrides_hash,
            entry_hash: fnv1a_bytes(entry.as_bytes()),
        }
    }
}

struct StoredStage {
    entry: Box<str>,
    spirv_bytes: Arc<[u8]>,
}

fn parse_file(
    bytes: &[u8],
    expected_build_key: [u8; BUILD_KEY_LEN],
) -> Option<BTreeMap<StageLookupKey, StoredStage>> {
    if bytes.len() < HEADER_LEN + 4 || bytes[..4] != MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    if version != VERSION || bytes[8..16] != expected_build_key {
        return None;
    }
    let expected_hash = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let payload = &bytes[HEADER_LEN..];
    if fnv1a_bytes(payload) != expected_hash {
        return None;
    }
    let count = u32::from_le_bytes(payload[..4].try_into().ok()?) as usize;
    if count > MAX_ENTRIES {
        return None;
    }
    let mut cursor = 4usize;
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        if cursor + 19 > payload.len() {
            return None;
        }
        let source_hash = u64::from_le_bytes(payload[cursor..cursor + 8].try_into().ok()?);
        let stage = payload[cursor + 8];
        let overrides_hash = u64::from_le_bytes(payload[cursor + 9..cursor + 17].try_into().ok()?);
        let entry_len =
            u16::from_le_bytes(payload[cursor + 17..cursor + 19].try_into().ok()?) as usize;
        cursor += 19;
        if cursor + entry_len + 4 > payload.len() {
            return None;
        }
        let entry = std::str::from_utf8(&payload[cursor..cursor + entry_len]).ok()?;
        cursor += entry_len;
        let byte_len = u32::from_le_bytes(payload[cursor..cursor + 4].try_into().ok()?) as usize;
        cursor += 4;
        if cursor + byte_len > payload.len() {
            return None;
        }
        let spirv = &payload[cursor..cursor + byte_len];
        cursor += byte_len;
        if !valid_spirv_bytes(spirv) {
            return None;
        }
        let key = StageLookupKey::new(source_hash, stage, entry, overrides_hash);
        entries.insert(
            key,
            StoredStage {
                entry: entry.into(),
                spirv_bytes: Arc::from(spirv),
            },
        );
    }
    (cursor == payload.len()).then_some(entries)
}

fn serialize_entries(
    build_key: [u8; BUILD_KEY_LEN],
    entries: &BTreeMap<StageLookupKey, StoredStage>,
) -> (Vec<u8>, usize) {
    let mut written = 0u32;
    let mut payload = Vec::new();
    payload.extend_from_slice(&0u32.to_le_bytes());
    for (key, stored) in entries.iter().take(MAX_ENTRIES) {
        let entry_bytes = stored.entry.as_bytes();
        let (Ok(entry_len), Ok(spirv_len)) = (
            u16::try_from(entry_bytes.len()),
            u32::try_from(stored.spirv_bytes.len()),
        ) else {
            continue;
        };
        payload.extend_from_slice(&key.source_hash.to_le_bytes());
        payload.push(key.stage);
        payload.extend_from_slice(&key.overrides_hash.to_le_bytes());
        payload.extend_from_slice(&entry_len.to_le_bytes());
        payload.extend_from_slice(entry_bytes);
        payload.extend_from_slice(&spirv_len.to_le_bytes());
        payload.extend_from_slice(&stored.spirv_bytes);
        written += 1;
    }
    payload[..4].copy_from_slice(&written.to_le_bytes());
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&build_key);
    out.extend_from_slice(&fnv1a_bytes(&payload).to_le_bytes());
    out.extend_from_slice(&payload);
    (out, written as usize)
}

pub(crate) struct SpirvStageCache {
    device: wgpu::Device,
    path: PathBuf,
    build_key: [u8; BUILD_KEY_LEN],
    entries: Mutex<BTreeMap<StageLookupKey, StoredStage>>,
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
        let entries = match std::fs::read(&path) {
            Ok(bytes) => {
                if let Some(parsed) = parse_file(&bytes, build_key) {
                    log::info!(
                        "[spirv-cache] loaded {} B ({} stages) from disk",
                        bytes.len(),
                        parsed.len(),
                    );
                    parsed
                } else {
                    log::info!("[spirv-cache] stale or invalid cache ignored");
                    BTreeMap::new()
                }
            }
            Err(_) => BTreeMap::new(),
        };
        let cache = Arc::new(Self {
            device: device.clone(),
            path,
            build_key,
            entries: Mutex::new(entries),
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
        stage: naga::ShaderStage,
        entry: &str,
        overrides_hash: u64,
    ) -> Option<wgpu::ShaderModule> {
        let key = StageLookupKey::new(source_hash, stage_tag(stage), entry, overrides_hash);
        let bytes = {
            let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            guard
                .get(&key)
                .filter(|stored| stored.entry.as_ref() == entry)
                .map(|stored| Arc::clone(&stored.spirv_bytes))
        }?;
        let module = create_vulkan_spirv_passthrough_module(&self.device, &bytes)?;
        SPIRV_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
        Some(module)
    }

    pub(crate) fn compile_and_store(
        &self,
        source_hash: u64,
        stage: naga::ShaderStage,
        entry: &str,
        overrides_hash: u64,
        module: &naga::Module,
        binding_map: naga::back::spv::BindingMap,
    ) -> Option<wgpu::ShaderModule> {
        let bytes = compile_naga_to_spirv(module, stage, entry, binding_map)?;
        let shader = create_vulkan_spirv_passthrough_module(&self.device, &bytes)?;
        let key = StageLookupKey::new(source_hash, stage_tag(stage), entry, overrides_hash);
        let inserted = {
            let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.len() < MAX_ENTRIES && !guard.contains_key(&key) {
                guard.insert(
                    key,
                    StoredStage {
                        entry: entry.into(),
                        spirv_bytes: Arc::from(bytes),
                    },
                );
                true
            } else {
                false
            }
        };
        if inserted {
            self.dirty.store(true, Ordering::Release);
            crate::pipeline_persist::note_change();
        }
        Some(shader)
    }

    pub(crate) fn persist_if_dirty(&self) {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let started = Instant::now();
        let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut merged = std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| parse_file(&bytes, self.build_key))
            .unwrap_or_default();
        {
            let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            for (&key, stored) in guard.iter() {
                if merged.len() >= MAX_ENTRIES {
                    break;
                }
                merged.entry(key).or_insert_with(|| StoredStage {
                    entry: stored.entry.clone(),
                    spirv_bytes: Arc::clone(&stored.spirv_bytes),
                });
            }
        }
        let (bytes, count) = serialize_entries(self.build_key, &merged);
        match write_atomic_parts(&self.path, &[&bytes]) {
            Ok(()) => log::info!(
                "[spirv-cache] persisted {} B ({} stages) in {:.1} ms",
                bytes.len(),
                count,
                crate::render::instant_ms(started, Instant::now()),
            ),
            Err(error) => {
                self.dirty.store(true, Ordering::Release);
                log::warn!("[spirv-cache] write {:?}: {error}", self.path);
            }
        }
    }
}

/// Returns how many folded Vulkan shader stages this process loaded from the
/// persisted SPIR-V stage cache without invoking runtime WGSL parsing or folding.
pub fn spirv_cache_hits() -> u64 {
    SPIRV_CACHE_HITS.load(Ordering::Relaxed)
}
