// The kept outputs of layers their shader alone draws, kept on disk between
// launches beside the pipeline cache: a launch uploads the pixels an earlier
// one drew in place of drawing them again. The file names each output by
// what it draws, so an output whose shader or uniforms changed is drawn
// afresh. An output goes to the file when the frame after its fill shows it
// again, so a layer drawn anew every frame never does. A parent that the
// cache keeps around outputs shows them again when the next frame draws it
// from the cache. An output no launch used for a few launches goes.

#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};
use std::{
    hash::{Hash, Hasher},
    ops::Range,
    rc::Rc,
};

#[cfg(not(target_arch = "wasm32"))]
use cranpose_core::collections::map::HashMap;
use cranpose_core::collections::map::HashSet;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::FxHasher;

#[cfg(not(target_arch = "wasm32"))]
use crate::{
    frame_graph::upload_texture,
    kept_pixels_file::{Indexed, Published, Writer, read_index},
};
use crate::{
    frame_graph::{
        FrameCommandStats,
        texture_copies::{ReadBackState, ReadBackStatus, TextureReadBack, read_back_textures},
        texture_format_bytes_per_pixel,
    },
    kept_pixels_file::{Drawn, Head},
    offscreen::OffscreenTarget,
};

#[cfg(any(target_arch = "wasm32", test))]
#[path = "kept_pixels_memory.rs"]
mod memory;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct KeptPixels {
    // none where the app gives no file
    file: Option<KeptFile>,
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct KeptPixels {
    memory: memory::KeptMemory,
}

#[cfg(not(target_arch = "wasm32"))]
struct KeptFile {
    path: PathBuf,
    launch: u32,
    // the file as this launch found it, held open so its pixels stay
    // readable after a write replaces it
    earlier: Option<File>,
    // where the pixels of earlier launches lie in `earlier`, by key
    index: HashMap<u64, Indexed>,
    // the keys this launch kept or uploaded, whose pixels stay on disk
    used: HashSet<u64>,
    // keys queued for readback or sent to the writer, not yet published to `index`
    pending_write: HashSet<u64>,
    // keys already handed to the writer thread and awaiting flush/publish
    in_writer: HashSet<u64>,
    // the outputs this frame drew, and those the last submitted frame drew,
    // which this frame keeps when it shows them again
    drawn: FrameOutputs,
    last_drawn: FrameOutputs,
    // the device and queue that draw the outputs, from the first kept one
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    // outputs drawn this frame, to copy once the frame is submitted
    requested: Vec<Requested>,
    // copies of drawn outputs in flight to buffers the CPU reads
    reading: Vec<Reading>,
    // started with the launch's first drawn output
    writer: Option<Writer>,
    // the pixels of this frame's uploads, released at its end: a frame
    // that uploads usually uploads many, and later frames seldom do
    upload: Vec<u8>,
}

// The outputs a frame drew. A parent that the cache kept around some of
// them names the outputs drawn inside it.
#[derive(Default)]
struct FrameOutputs {
    outputs: Vec<LayerRasterCacheKey>,
    // each kept parent with the range of `outputs` drawn inside it
    parents: Vec<(LayerRasterCacheKey, Range<usize>)>,
}

impl FrameOutputs {
    fn clear(&mut self) {
        self.outputs.clear();
        self.parents.clear();
    }

    // The outputs drawn inside `parent`.
    fn inside(&self, parent: &LayerRasterCacheKey) -> &[LayerRasterCacheKey] {
        self.parents
            .iter()
            .find(|(kept, _)| kept == parent)
            .and_then(|(_, range)| self.outputs.get(range.clone()))
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub(crate) struct KeptSurface {
    pub(crate) target: Rc<OffscreenTarget>,
    pub(crate) origin: [u32; 2],
    pub(crate) size: [u32; 2],
}

struct Requested {
    key: u64,
    surface: KeptSurface,
}

struct Reading {
    head: Head,
    // the bytes of a row of pixels, and of a row in the buffer
    unpadded: u32,
    row: u32,
    buffer: wgpu::Buffer,
    state: ReadBackState,
}

struct ShownSink<'a> {
    used: &'a mut HashSet<u64>,
    pending: &'a mut HashSet<u64>,
    requested: &'a mut Vec<Requested>,
}

fn collect_shown_requests(
    last: &FrameOutputs,
    has_key: impl Fn(u64) -> bool,
    sink: &mut ShownSink<'_>,
    (key, surface): (&LayerRasterCacheKey, KeptSurface),
    kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
) {
    if last.outputs.is_empty() {
        return;
    }
    let mut request = |entry_key: &LayerRasterCacheKey, entry_surface: KeptSurface| {
        let hashed = disk_key(entry_key);
        sink.used.insert(hashed);
        if !has_key(hashed) && sink.pending.insert(hashed) {
            sink.requested.push(Requested {
                key: hashed,
                surface: entry_surface,
            });
        }
    };
    if last.outputs.contains(key) {
        request(key, surface);
    }
    for inside in last.inside(key) {
        if let Some(inside_surface) = kept(inside) {
            request(inside, inside_surface);
        }
    }
}

fn collect_unchanged_requests(
    last: &FrameOutputs,
    has_key: impl Fn(u64) -> bool,
    sink: &mut ShownSink<'_>,
    kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
) {
    for key in &last.outputs {
        let Some(surface) = kept(key) else {
            continue;
        };
        let hashed = disk_key(key);
        sink.used.insert(hashed);
        if !has_key(hashed) && sink.pending.insert(hashed) {
            sink.requested.push(Requested {
                key: hashed,
                surface,
            });
        }
    }
}

// Caps concurrent MAP_READ staging buffers so multi-surface shader screens
// (such as 64-layer launches) do not spike GPU/unified memory during readback.
const MAX_IN_FLIGHT_READ_BACKS: usize = 4;
const MAX_IN_FLIGHT_READ_BACK_BYTES: u64 = 1024 * 1024;

#[inline(never)]
fn submit_read_backs(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    launch: u32,
    requested: &mut Vec<Requested>,
    pending_write: &mut HashSet<u64>,
    reading: &mut Vec<Reading>,
) {
    let mut in_flight_count = reading.len();
    let mut in_flight_bytes: u64 = reading
        .iter()
        .map(|entry| u64::from(entry.row) * u64::from(entry.head.height))
        .sum();
    let mut copies: Vec<(KeptSurface, Reading)> = Vec::new();
    let mut deferred: Vec<Requested> = Vec::new();
    for item in requested.drain(..) {
        if !deferred.is_empty() {
            deferred.push(item);
            continue;
        }
        let format = item.surface.target.texture().format();
        let bytes = pixel_bytes(format, item.surface.size[0], item.surface.size[1]);
        let over_cap = in_flight_count >= MAX_IN_FLIGHT_READ_BACKS
            || (in_flight_count > 0
                && in_flight_bytes.saturating_add(bytes) > MAX_IN_FLIGHT_READ_BACK_BYTES);
        if over_cap {
            deferred.push(item);
            continue;
        }
        let Requested { key, surface } = item;
        let Some(read) = Reading::new(device, key, &surface, launch) else {
            pending_write.remove(&key);
            continue;
        };
        in_flight_count += 1;
        in_flight_bytes =
            in_flight_bytes.saturating_add(u64::from(read.row) * u64::from(read.head.height));
        copies.push((surface, read));
    }
    *requested = deferred;
    if copies.is_empty() {
        return;
    }
    read_back_textures(
        device,
        queue,
        copies.iter().map(|(surface, read)| TextureReadBack {
            source: &surface.target,
            origin: surface.origin,
            size: surface.size,
            buffer: &read.buffer,
            bytes_per_row: read.row,
            state: read.state.clone(),
        }),
    );
    reading.extend(copies.into_iter().map(|(_, read)| read));
}

// A layer cache key as the file names it.
pub(crate) fn disk_key(key: &LayerRasterCacheKey) -> u64 {
    let mut hasher = FxHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

fn format_key(format: wgpu::TextureFormat) -> u64 {
    let mut hasher = FxHasher::default();
    format.hash(&mut hasher);
    hasher.finish()
}

// The bytes of a row of `width` pixels of `format`; none past u32.
fn row_bytes(format: wgpu::TextureFormat, width: u32) -> Option<u32> {
    u32::try_from(texture_format_bytes_per_pixel(format))
        .ok()?
        .checked_mul(width)
}

fn pixel_bytes(format: wgpu::TextureFormat, width: u32, height: u32) -> u64 {
    texture_format_bytes_per_pixel(format) * u64::from(width) * u64::from(height)
}

#[cfg(target_arch = "wasm32")]
impl KeptPixels {
    pub(crate) fn load() -> Self {
        Self {
            memory: memory::KeptMemory::new(),
        }
    }

    pub(crate) fn load_blob(&mut self, bytes: &[u8]) {
        self.memory.load_blob(bytes);
    }

    pub(crate) fn take_snapshot(&mut self) -> Option<Vec<u8>> {
        self.memory.take_snapshot()
    }

    pub(crate) fn holds(
        &mut self,
        key: u64,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> bool {
        self.memory.holds(key, size, format)
    }

    pub(crate) fn upload(
        &mut self,
        queue: &wgpu::Queue,
        key: u64,
        target: &OffscreenTarget,
    ) -> Option<FrameCommandStats> {
        self.memory.upload(queue, key, target)
    }

    pub(crate) fn drew(&mut self, gpu: (&wgpu::Device, &wgpu::Queue), key: LayerRasterCacheKey) {
        self.memory.drew(gpu, key);
    }

    pub(crate) fn mark(&self) -> usize {
        self.memory.mark()
    }

    pub(crate) fn kept_around(&mut self, parent: LayerRasterCacheKey, mark: usize) {
        self.memory.kept_around(parent, mark);
    }

    pub(crate) fn shown(
        &mut self,
        key: &LayerRasterCacheKey,
        surface: KeptSurface,
        kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
        self.memory.shown(key, surface, kept);
    }

    pub(crate) fn shown_unchanged(
        &mut self,
        kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
        self.memory.shown_unchanged(kept);
    }

    pub(crate) fn forget_unsubmitted(&mut self) {
        self.memory.forget_unsubmitted();
    }

    pub(crate) fn awaits_frame(&self) -> bool {
        self.memory.awaits_frame()
    }

    pub(crate) fn end_frame(&mut self) {
        self.memory.end_frame();
    }

    pub(crate) fn trim_idle(&mut self) {
        self.memory.trim_idle();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl KeptPixels {
    // The index of the pixels the last launches kept, beside the pipeline
    // cache file; nothing where the app gives no file.
    pub(crate) fn load() -> Self {
        let path = crate::pipeline_disk_cache::file_path();
        let file = path.map(|path| {
            let path = path.with_extension("pixels");
            let (launch, earlier, index) = match File::open(path.with_extension("probe-empty")).ok().and_then(read_index) {
                Some((launch, earlier, index)) => (launch, Some(earlier), index),
                None => (0, None, HashMap::default()),
            };
            if !index.is_empty() {
                log::info!("[kept-pixels] found {} outputs", index.len());
            }
            KeptFile {
                path,
                launch: launch.wrapping_add(1),
                earlier,
                index,
                used: HashSet::default(),
                pending_write: HashSet::default(),
                in_writer: HashSet::default(),
                drawn: FrameOutputs::default(),
                last_drawn: FrameOutputs::default(),
                gpu: None,
                requested: Vec::new(),
                reading: Vec::new(),
                writer: None,
                upload: Vec::new(),
            }
        });
        Self { file }
    }

    // Whether an earlier launch or an earlier draw of this launch kept the
    // pixels of a `format` target of `size` under `key`.
    pub(crate) fn holds(
        &mut self,
        key: u64,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> bool {
        let Some(file) = self.file.as_mut() else {
            return false;
        };
        file.sync_published();
        if !file.index.contains_key(&key) && file.in_writer.contains(&key) {
            let flushed = if let Some(writer) = &file.writer {
                #[cfg(target_os = "ios")]
                {
                    writer.flush_timeout(web_time::Duration::from_millis(150))
                }
                #[cfg(not(target_os = "ios"))]
                {
                    writer.flush();
                    true
                }
            } else {
                true
            };
            file.sync_published();
            if flushed && !file.index.contains_key(&key) {
                file.in_writer.remove(&key);
                file.pending_write.remove(&key);
            }
        }
        file.index.get(&key).is_some_and(|indexed| {
            let head = indexed.head;
            head.format == format_key(format)
                && (head.width, head.height) == size
                && u64::from(head.len) == pixel_bytes(format, head.width, head.height)
        })
    }

    // Uploads the pixels an earlier launch kept under `key` into `target`;
    // none when none fit it or the file cannot be read.
    pub(crate) fn upload(
        &mut self,
        queue: &wgpu::Queue,
        key: u64,
        target: &OffscreenTarget,
    ) -> Option<FrameCommandStats> {
        let format = target.texture().format();
        if !self.holds(key, (target.width, target.height), format) {
            return None;
        }
        let file = self.file.as_mut()?;
        let indexed = file.index.get(&key).copied()?;
        let earlier = file.earlier.as_mut()?;
        file.upload.resize(indexed.head.len as usize, 0);
        let read = earlier
            .seek(SeekFrom::Start(indexed.offset))
            .and_then(|_| earlier.read_exact(&mut file.upload));
        if let Err(error) = read {
            log::warn!("[kept-pixels] read {:?}: {error}", file.path);
            file.index.remove(&key);
            return None;
        }
        let stats = upload_texture(
            queue,
            target.texture().as_image_copy(),
            &file.upload,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes(format, target.width)?),
                rows_per_image: Some(target.height),
            },
            target.texture().size(),
        );
        file.used.insert(key);
        Some(stats)
    }

    // Notes that this frame drew the output under `key` with `device`.
    pub(crate) fn drew(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        key: LayerRasterCacheKey,
    ) {
        if let Some(file) = self.file.as_mut() {
            file.gpu
                .get_or_insert_with(|| (device.clone(), queue.clone()));
            file.drawn.outputs.push(key);
        }
    }

    // Where the outputs this frame draws from now on start: the outputs
    // drawn inside a parent start at its mark.
    pub(crate) fn mark(&self) -> usize {
        self.file
            .as_ref()
            .map_or(0, |file| file.drawn.outputs.len())
    }

    // Notes that the cache keeps `parent`, inside which this frame drew the
    // outputs since `mark`.
    pub(crate) fn kept_around(&mut self, parent: LayerRasterCacheKey, mark: usize) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let drawn = file.drawn.outputs.len();
        if mark < drawn {
            file.drawn.parents.push((parent, mark..drawn));
        }
    }

    // Keeps the outputs that the cache entry under `key` shows again when
    // the last submitted frame drew them: the entry's own output in `surface`
    // with the outputs drawn inside it, whose surfaces `kept` finds.
    pub(crate) fn shown(
        &mut self,
        key: &LayerRasterCacheKey,
        surface: KeptSurface,
        kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        file.sync_published();
        let mut sink = ShownSink {
            used: &mut file.used,
            pending: &mut file.pending_write,
            requested: &mut file.requested,
        };
        collect_shown_requests(
            &file.last_drawn,
            |k| file.index.contains_key(&k),
            &mut sink,
            (key, surface),
            kept,
        );
    }

    // Marks every output drawn by the previous frame as still shown on an
    // unchanged skipped frame so readbacks run without redrawing the surface.
    pub(crate) fn shown_unchanged(
        &mut self,
        kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        if file.last_drawn.outputs.is_empty() {
            return;
        }
        file.sync_published();
        let mut sink = ShownSink {
            used: &mut file.used,
            pending: &mut file.pending_write,
            requested: &mut file.requested,
        };
        collect_unchanged_requests(
            &file.last_drawn,
            |k| file.index.contains_key(&k),
            &mut sink,
            kept,
        );
    }

    // Forgets the outputs of a frame that submitted nothing: their targets
    // hold no drawn pixels.
    pub(crate) fn forget_unsubmitted(&mut self) {
        if let Some(file) = self.file.as_mut() {
            file.drawn.clear();
        }
    }

    // Whether outputs wait for a later frame: one that shows them again, one
    // that submits deferred readbacks, or one that collects their copies.
    pub(crate) fn awaits_frame(&self) -> bool {
        self.file.as_ref().is_some_and(|file| {
            !file.last_drawn.outputs.is_empty()
                || !file.requested.is_empty()
                || !file.reading.is_empty()
        })
    }

    // Reclaims published writer state and tears down the idle background writer
    // thread and scratch buffers once all queued outputs are persisted.
    pub(crate) fn trim_idle(&mut self) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        file.sync_published();
        if let Some(writer) = file.writer.as_mut() {
            writer.reap_finished();
        }
        if file.last_drawn.outputs.is_empty()
            && file.requested.is_empty()
            && file.reading.is_empty()
        {
            file.gpu = None;
            file.upload = Vec::new();
            file.requested = Vec::new();
            file.reading = Vec::new();
            if file.in_writer.is_empty() && file.pending_write.is_empty() {
                file.writer = None;
            }
        }
    }

    // Ends a frame: copies the outputs it drew to buffers the CPU reads, and
    // hands the copies that finished to the file.
    pub(crate) fn end_frame(&mut self) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        file.sync_published();
        std::mem::swap(&mut file.last_drawn, &mut file.drawn);
        file.drawn.clear();
        file.upload = Vec::new();
        let Some((device, queue)) = file.gpu.clone() else {
            return;
        };
        if !file.requested.is_empty() {
            file.read_back(&device, &queue);
        }
        if !file.reading.is_empty() {
            if let Err(error) = device.poll(wgpu::PollType::Poll) {
                log::warn!("[kept-pixels] poll: {error}");
            }
            file.write_finished();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl KeptFile {
    fn sync_published(&mut self) {
        let Some(writer) = &self.writer else {
            return;
        };
        while let Some(published) = writer.try_recv_published() {
            match published {
                Published::Replaced { file, index } => {
                    self.pending_write.retain(|key| !index.contains_key(key));
                    self.in_writer.retain(|key| !index.contains_key(key));
                    self.earlier = Some(file);
                    self.index = index;
                }
                Published::Appended(entries) => {
                    for (key, indexed) in entries {
                        self.pending_write.remove(&key);
                        self.in_writer.remove(&key);
                        self.index.insert(key, indexed);
                    }
                }
            }
        }
    }

    fn read_back(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        submit_read_backs(
            device,
            queue,
            self.launch,
            &mut self.requested,
            &mut self.pending_write,
            &mut self.reading,
        );
    }

    fn write_finished(&mut self) {
        let mut drawn = Vec::new();
        for reading in self.reading.extract_if(.., |reading| {
            reading.state.status() != ReadBackStatus::Pending
        }) {
            let key = reading.head.key;
            match reading.into_drawn() {
                Some(entry) => drawn.push(entry),
                None => {
                    self.pending_write.remove(&key);
                }
            }
        }
        if drawn.is_empty() {
            return;
        }
        if self.writer.is_none() {
            self.writer = Writer::spawn(self.path.clone(), self.launch);
        }
        let keys: Vec<u64> = drawn.iter().map(|entry| entry.head.key).collect();
        if let Some(writer) = self.writer.as_mut()
            && writer.send(drawn, self.used.clone())
        {
            self.in_writer.extend(keys);
        } else {
            for key in keys {
                self.pending_write.remove(&key);
            }
        }
    }
}

impl Reading {
    // A buffer to copy `surface`, drawn this launch, into; none when a row
    // of its pixels passes u32.
    fn new(device: &wgpu::Device, key: u64, surface: &KeptSurface, launch: u32) -> Option<Self> {
        let [width, height] = surface.size;
        let format = surface.target.texture().format();
        let unpadded = row_bytes(format, width)?;
        let row = unpadded.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Kept Pixels"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Some(Self {
            head: Head {
                key,
                format: format_key(format),
                width,
                height,
                last: launch,
                len: unpadded * height,
            },
            unpadded,
            row,
            buffer,
            state: ReadBackState::default(),
        })
    }

    // The pixels the buffer holds, its rows' padding left out; none when
    // the buffer cannot be read.
    fn into_drawn(self) -> Option<Drawn> {
        if self.state.status() != ReadBackStatus::Readable {
            return None;
        }
        let bytes = self.buffer.slice(..).get_mapped_range().ok().map(|view| {
            let used = self.unpadded as usize;
            let mut bytes = Vec::with_capacity(self.head.len as usize);
            for line in view
                .chunks(self.row as usize)
                .take(self.head.height as usize)
            {
                bytes.extend_from_slice(&line[..used]);
            }
            bytes
        });
        self.buffer.unmap();
        Some(Drawn {
            head: self.head,
            bytes: bytes?,
        })
    }
}
