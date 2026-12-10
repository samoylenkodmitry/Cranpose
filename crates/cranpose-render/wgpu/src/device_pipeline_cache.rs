// The pipeline cache of one device, shared by every renderer on it: the
// windows of a desktop app draw on one device. The cache file loads once,
// one recorder keeps what any of them drew, and one watcher writes the file.
// Each renderer of its own would read the file again, and its watcher would
// write the file with its own records, over the other renderers' records.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::{
    pipeline_disk_cache::{self, FirstScreenPipelines, Loaded, PersistWatcher},
    pipeline_recorder::PipelineRecorder,
    pipeline_records::PipelineRecords,
};

pub(crate) struct DevicePipelineCache {
    // Held so the cache of a lost device is never taken for its successor's.
    device: Arc<wgpu::Device>,
    pub(crate) cache: Option<wgpu::PipelineCache>,
    pub(crate) records: Arc<PipelineRecords>,
    pub(crate) updated: bool,
    pub(crate) first_screen: FirstScreenPipelines,
    pub(crate) recorder: PipelineRecorder,
    watcher: Option<PersistWatcher>,
}

// The caches of the devices that renderers draw on now.
static LIVE: Mutex<Vec<Weak<DevicePipelineCache>>> = Mutex::new(Vec::new());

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
        let Loaded {
            cache,
            records,
            updated,
            first_screen,
        } = pipeline_disk_cache::load(device);
        let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cache) = Self::find_live(&mut live, device) {
            return cache;
        }
        let recorder = PipelineRecorder::default();
        let watcher = pipeline_disk_cache::spawn_persist_watcher(
            cache.clone(),
            Arc::clone(&records),
            recorder.clone(),
        );
        let shared = Arc::new(Self {
            device: Arc::clone(device),
            cache,
            records,
            updated,
            first_screen,
            recorder,
            watcher,
        });
        live.push(Arc::downgrade(&shared));
        shared
    }

    // Whether a file keeps the cache: a watcher writes what changes.
    pub(crate) fn has_watcher(&self) -> bool {
        self.watcher.is_some()
    }
}
