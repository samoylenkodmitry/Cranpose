// In-memory kept-pixel store backed by browser persistence (`CKP2` blobs in
// IndexedDB on `wasm32`), enabling synchronous Frame-0 texture uploads of
// offscreen runtime shader outputs across page reloads without recompiling.

use cranpose_core::collections::map::{HashMap, HashSet};
use cranpose_render_common::raster_cache::LayerRasterCacheKey;

use super::{
    FrameOutputs, KeptSurface, Reading, Requested, ShownSink, collect_shown_requests, format_key,
    pixel_bytes, row_bytes, submit_read_backs,
};
use crate::{
    frame_graph::{FrameCommandStats, texture_copies::ReadBackStatus, upload_texture},
    kept_pixels_file::{Drawn, WEB_MOST_BYTES, decode_blob, encode_blob},
    offscreen::OffscreenTarget,
};

#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        dead_code,
        reason = "GPU readback/upload methods are wired on wasm32; native unit tests exercise blob loading, eviction, and snapshot gating"
    )
)]
pub(super) struct KeptMemory {
    launch: u32,
    entries: HashMap<u64, Drawn>,
    used: HashSet<u64>,
    pending_write: HashSet<u64>,
    drawn: FrameOutputs,
    last_drawn: FrameOutputs,
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    requested: Vec<Requested>,
    reading: Vec<Reading>,
    dirty: bool,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        dead_code,
        reason = "GPU readback/upload methods are wired on wasm32; native unit tests exercise blob loading, eviction, and snapshot gating"
    )
)]
impl KeptMemory {
    pub(super) fn new() -> Self {
        Self {
            launch: 1,
            entries: HashMap::default(),
            used: HashSet::default(),
            pending_write: HashSet::default(),
            drawn: FrameOutputs::default(),
            last_drawn: FrameOutputs::default(),
            gpu: None,
            requested: Vec::new(),
            reading: Vec::new(),
            dirty: false,
        }
    }

    pub(super) fn load_blob(&mut self, bytes: &[u8]) {
        let Some((launch, entries)) = decode_blob(bytes) else {
            return;
        };
        if !entries.is_empty() {
            log::info!("[kept-pixels] loaded {} outputs from cache", entries.len());
        }
        self.launch = launch.wrapping_add(1);
        self.entries = entries;
        self.used.clear();
        self.pending_write.clear();
        self.dirty = false;
    }

    pub(super) fn holds(&self, key: u64, size: (u32, u32), format: wgpu::TextureFormat) -> bool {
        self.entries.get(&key).is_some_and(|entry| {
            let head = entry.head;
            head.format == format_key(format)
                && (head.width, head.height) == size
                && u64::from(head.len) == pixel_bytes(format, head.width, head.height)
                && entry.bytes.len() == head.len as usize
        })
    }

    pub(super) fn upload(
        &mut self,
        queue: &wgpu::Queue,
        key: u64,
        target: &OffscreenTarget,
    ) -> Option<FrameCommandStats> {
        let format = target.texture().format();
        if !self.holds(key, (target.width, target.height), format) {
            return None;
        }
        let bytes = &self.entries.get(&key)?.bytes;
        let stats = upload_texture(
            queue,
            target.texture().as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes(format, target.width)?),
                rows_per_image: Some(target.height),
            },
            target.texture().size(),
        );
        self.used.insert(key);
        Some(stats)
    }

    pub(super) fn drew(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        key: LayerRasterCacheKey,
    ) {
        self.gpu
            .get_or_insert_with(|| (device.clone(), queue.clone()));
        self.drawn.outputs.push(key);
    }

    pub(super) fn mark(&self) -> usize {
        self.drawn.outputs.len()
    }

    pub(super) fn kept_around(&mut self, parent: LayerRasterCacheKey, mark: usize) {
        let drawn = self.drawn.outputs.len();
        if mark < drawn {
            self.drawn.parents.push((parent, mark..drawn));
        }
    }

    pub(super) fn shown(
        &mut self,
        key: &LayerRasterCacheKey,
        surface: KeptSurface,
        kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
        let mut sink = ShownSink {
            used: &mut self.used,
            pending: &mut self.pending_write,
            requested: &mut self.requested,
        };
        collect_shown_requests(
            &self.last_drawn,
            |k| self.entries.contains_key(&k),
            &mut sink,
            (key, surface),
            kept,
        );
    }

    pub(super) fn forget_unsubmitted(&mut self) {
        self.drawn.clear();
    }

    pub(super) fn awaits_frame(&self) -> bool {
        !self.last_drawn.outputs.is_empty() || !self.reading.is_empty()
    }

    pub(super) fn end_frame(&mut self) {
        std::mem::swap(&mut self.last_drawn, &mut self.drawn);
        self.drawn.clear();
        let Some((device, queue)) = self.gpu.clone() else {
            return;
        };
        if !self.requested.is_empty() {
            submit_read_backs(
                &device,
                &queue,
                self.launch,
                &mut self.requested,
                &mut self.pending_write,
                &mut self.reading,
            );
        }
        if !self.reading.is_empty() {
            let _ = device.poll(wgpu::PollType::Poll);
            self.collect_finished();
        }
    }

    fn collect_finished(&mut self) {
        let mut added = false;
        for reading in self
            .reading
            .extract_if(.., |r| r.state.status() != ReadBackStatus::Pending)
        {
            let key = reading.head.key;
            self.pending_write.remove(&key);
            if let Some(entry) = reading.into_drawn()
                && u64::from(entry.head.len) <= WEB_MOST_BYTES
            {
                self.entries.insert(key, entry);
                added = true;
            }
        }
        if added {
            self.trim_to_budget();
            self.dirty = true;
        }
    }

    fn trim_to_budget(&mut self) {
        let mut total: u64 = self.entries.values().map(|e| u64::from(e.head.len)).sum();
        if total <= WEB_MOST_BYTES {
            return;
        }
        let launch = self.launch;
        let mut order: Vec<(u64, u32, u64)> = self
            .entries
            .iter()
            .map(|(&k, e)| {
                let last = if self.used.contains(&k) {
                    launch
                } else {
                    e.head.last
                };
                (k, launch.wrapping_sub(last), u64::from(e.head.len))
            })
            .collect();
        // Drop oldest entries first until within the browser pixel budget.
        order.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (key, _, len) in order {
            if total <= WEB_MOST_BYTES {
                break;
            }
            if self.entries.remove(&key).is_some() {
                total = total.saturating_sub(len);
            }
        }
    }

    pub(super) fn take_snapshot(&mut self) -> Option<Vec<u8>> {
        if !self.dirty || !self.reading.is_empty() || !self.last_drawn.outputs.is_empty() {
            return None;
        }
        self.dirty = false;
        Some(encode_blob(
            self.launch,
            WEB_MOST_BYTES,
            &self.entries,
            &self.used,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kept_pixels_file::Head;

    #[test]
    fn memory_store_loads_ckp2_blob_checks_format_and_gates_snapshots() {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let len = (8 * 4 * 4) as u32;
        let mut entries = HashMap::default();
        entries.insert(
            77,
            Drawn {
                head: Head {
                    key: 77,
                    format: format_key(format),
                    width: 8,
                    height: 4,
                    last: 3,
                    len,
                },
                bytes: vec![0xab; len as usize],
            },
        );
        let blob = encode_blob(3, WEB_MOST_BYTES, &entries, &HashSet::default());

        let mut mem = KeptMemory::new();
        mem.load_blob(&blob);
        assert!(mem.holds(77, (8, 4), format));
        assert!(!mem.holds(77, (4, 4), format));
        assert!(!mem.holds(77, (8, 4), wgpu::TextureFormat::Bgra8Unorm));
        assert!(mem.take_snapshot().is_none());

        mem.dirty = true;
        let exported = mem.take_snapshot().expect("dirty memory exports snapshot");
        assert!(mem.take_snapshot().is_none());
        let (launch, redecoded) = decode_blob(&exported).expect("re-decode snapshot");
        assert_eq!(launch, 4);
        assert_eq!(redecoded[&77].bytes, vec![0xab; len as usize]);

        // Exercise budget trimming on oversized entries.
        mem.entries.insert(
            78,
            Drawn {
                head: Head {
                    key: 78,
                    format: format_key(format),
                    width: 8,
                    height: 4,
                    last: 0,
                    len: WEB_MOST_BYTES as u32,
                },
                bytes: Vec::new(),
            },
        );
        mem.used.insert(77);
        mem.trim_to_budget();
        assert!(mem.entries.contains_key(&77));
        assert!(!mem.entries.contains_key(&78));
    }
}
