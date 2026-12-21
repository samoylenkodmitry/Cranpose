// Persists runtime-folded SPIR-V stage bytecode for Vulkan in a cache file
// separate from the driver's `VkPipelineCache` blob and recorded pipeline plans.
// Compiles out completely on platforms without Vulkan (Apple, Windows, web, CranOS).

#[cfg(vulkan_spirv_cache)]
mod imp {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex, PoisonError, Weak,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };

    use web_time::Instant;

    use crate::pipeline_disk_cache::{
        BUILD_KEY_LEN, PERSIST_LOCK, create_vulkan_spirv_passthrough_module, file_path,
        write_atomic_parts,
    };

    const MAGIC: [u8; 4] = *b"CSPV";
    const VERSION: u32 = 1;
    const HEADER_LEN: usize = 24;
    const MAX_ENTRIES: usize = 256;
    const MAX_STAGE_BYTES: usize = 1024 * 1024;
    const SPIRV_MAGIC_LE: [u8; 4] = 0x0723_0203_u32.to_le_bytes();

    static SPIRV_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
    static LIVE_CACHES: Mutex<Vec<Weak<SpirvStageCache>>> = Mutex::new(Vec::new());

    pub(crate) fn hits() -> u64 {
        SPIRV_CACHE_HITS.load(Ordering::Relaxed)
    }

    use crate::folded_stage_cache::{fnv1a_bytes, stage_key_tag as stage_tag};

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

    fn valid_spirv_bytes(bytes: &[u8]) -> bool {
        bytes.len() >= 20
            && bytes.len() <= MAX_STAGE_BYTES
            && bytes.len().is_multiple_of(4)
            && bytes[..4] == SPIRV_MAGIC_LE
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
            let overrides_hash =
                u64::from_le_bytes(payload[cursor + 9..cursor + 17].try_into().ok()?);
            let entry_len =
                u16::from_le_bytes(payload[cursor + 17..cursor + 19].try_into().ok()?) as usize;
            cursor += 19;
            if cursor + entry_len + 4 > payload.len() {
                return None;
            }
            let entry = std::str::from_utf8(&payload[cursor..cursor + entry_len]).ok()?;
            cursor += entry_len;
            let byte_len =
                u32::from_le_bytes(payload[cursor..cursor + 4].try_into().ok()?) as usize;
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

    pub(crate) fn binding_map_from_groups(groups: &[(u32, &[u32])]) -> naga::back::spv::BindingMap {
        let mut map = naga::back::spv::BindingMap::default();
        for &(group, bindings) in groups {
            let mut sorted: Vec<u32> = bindings.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            for (dense, wgsl_binding) in (0u32..).zip(sorted) {
                insert_binding(&mut map, group, wgsl_binding, dense);
            }
        }
        map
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

    pub(crate) struct SpirvStageCache {
        device: wgpu::Device,
        path: PathBuf,
        build_key: [u8; BUILD_KEY_LEN],
        entries: Mutex<BTreeMap<StageLookupKey, StoredStage>>,
        dirty: AtomicBool,
    }

    impl SpirvStageCache {
        pub(crate) fn load(
            device: &wgpu::Device,
            build_key: [u8; BUILD_KEY_LEN],
        ) -> Option<Arc<Self>> {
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
}

#[cfg(not(vulkan_spirv_cache))]
mod imp {
    #[cfg(not(target_arch = "wasm32"))]
    use std::sync::Arc;

    pub(crate) fn hits() -> u64 {
        0
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) struct SpirvStageCache;

    #[cfg(not(target_arch = "wasm32"))]
    impl SpirvStageCache {
        #[inline]
        pub(crate) fn load(
            _device: &wgpu::Device,
            _build_key: [u8; crate::pipeline_disk_cache::BUILD_KEY_LEN],
        ) -> Option<Arc<Self>> {
            None
        }

        #[inline]
        pub(crate) fn for_device(_device: &wgpu::Device) -> Option<Arc<Self>> {
            None
        }

        #[inline]
        pub(crate) fn persist_if_dirty(&self) {}
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use imp::SpirvStageCache;
#[cfg(vulkan_spirv_cache)]
pub(crate) use imp::{binding_map_from_groups, dense_binding_map_from_module};

/// Returns how many folded Vulkan shader stages this process loaded from the
/// persisted SPIR-V stage cache without invoking runtime WGSL parsing or folding.
pub fn spirv_cache_hits() -> u64 {
    imp::hits()
}
