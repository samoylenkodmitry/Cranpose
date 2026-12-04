// The kept outputs of layers their shader alone draws, kept on disk between
// launches beside the pipeline cache: a launch uploads the pixels an earlier
// one drew in place of drawing them again. The file names each output by
// what it draws, so an output whose shader or uniforms changed is drawn
// afresh. An output goes to the file when the frame after its fill shows it
// again, so a layer drawn anew every frame never does. A parent that the
// cache keeps around outputs shows them again when the next frame draws it
// from the cache. An output no launch used for a few launches goes.

use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::File,
    hash::{Hash, Hasher},
    io::{Read, Seek, SeekFrom},
    ops::Range,
    path::PathBuf,
};

#[cfg(not(target_arch = "wasm32"))]
use cranpose_core::collections::map::{HashMap, HashSet};
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
#[cfg(not(target_arch = "wasm32"))]
use cranpose_ui_graphics::FxHasher;

use crate::{frame_graph::FrameCommandStats, offscreen::OffscreenTarget};
#[cfg(not(target_arch = "wasm32"))]
use crate::{
    frame_graph::{
        texture_copies::{ReadBackState, ReadBackStatus, TextureReadBack, read_back_textures},
        texture_format_bytes_per_pixel, upload_texture,
    },
    kept_pixels_file::{Drawn, Head, Indexed, Published, Writer, read_index},
};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct KeptPixels {
    // none where the app gives no file
    file: Option<KeptFile>,
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct KeptPixels;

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
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct FrameOutputs {
    outputs: Vec<LayerRasterCacheKey>,
    // each kept parent with the range of `outputs` drawn inside it
    parents: Vec<(LayerRasterCacheKey, Range<usize>)>,
}

#[cfg(not(target_arch = "wasm32"))]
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
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "browsers keep no disk pixel cache")
    )]
    pub(crate) target: Rc<OffscreenTarget>,
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "browsers keep no disk pixel cache")
    )]
    pub(crate) origin: [u32; 2],
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "browsers keep no disk pixel cache")
    )]
    pub(crate) size: [u32; 2],
}

#[cfg(not(target_arch = "wasm32"))]
struct Requested {
    key: u64,
    surface: KeptSurface,
}

#[cfg(not(target_arch = "wasm32"))]
struct Reading {
    head: Head,
    // the bytes of a row of pixels, and of a row in the buffer
    unpadded: u32,
    row: u32,
    buffer: wgpu::Buffer,
    state: ReadBackState,
}

// A layer cache key as the file names it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn disk_key(key: &LayerRasterCacheKey) -> u64 {
    let mut hasher = FxHasher::default();
    key.hash(&mut hasher);
    hasher.finish()
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn disk_key(_key: &LayerRasterCacheKey) -> u64 {
    0
}

#[cfg(not(target_arch = "wasm32"))]
fn format_key(format: wgpu::TextureFormat) -> u64 {
    let mut hasher = FxHasher::default();
    format.hash(&mut hasher);
    hasher.finish()
}

// The bytes of a row of `width` pixels of `format`; none past u32.
#[cfg(not(target_arch = "wasm32"))]
fn row_bytes(format: wgpu::TextureFormat, width: u32) -> Option<u32> {
    u32::try_from(texture_format_bytes_per_pixel(format))
        .ok()?
        .checked_mul(width)
}

#[cfg(not(target_arch = "wasm32"))]
fn pixel_bytes(format: wgpu::TextureFormat, width: u32, height: u32) -> u64 {
    texture_format_bytes_per_pixel(format) * u64::from(width) * u64::from(height)
}

#[cfg(target_arch = "wasm32")]
impl KeptPixels {
    pub(crate) fn load() -> Self {
        Self
    }

    pub(crate) fn holds(
        &mut self,
        _key: u64,
        _size: (u32, u32),
        _format: wgpu::TextureFormat,
    ) -> bool {
        false
    }

    pub(crate) fn upload(
        &mut self,
        _queue: &wgpu::Queue,
        _key: u64,
        _target: &OffscreenTarget,
    ) -> Option<FrameCommandStats> {
        None
    }

    pub(crate) fn drew(&mut self, _gpu: (&wgpu::Device, &wgpu::Queue), _key: LayerRasterCacheKey) {}

    pub(crate) fn mark(&self) -> usize {
        0
    }

    pub(crate) fn kept_around(&mut self, _parent: LayerRasterCacheKey, _mark: usize) {}

    pub(crate) fn shown(
        &mut self,
        _key: &LayerRasterCacheKey,
        _surface: KeptSurface,
        _kept: impl Fn(&LayerRasterCacheKey) -> Option<KeptSurface>,
    ) {
    }

    pub(crate) fn forget_unsubmitted(&mut self) {}

    pub(crate) fn awaits_frame(&self) -> bool {
        false
    }

    pub(crate) fn end_frame(&mut self) {}
}

#[cfg(not(target_arch = "wasm32"))]
impl KeptPixels {
    // The index of the pixels the last launches kept, beside the pipeline
    // cache file; nothing where the app gives no file.
    pub(crate) fn load() -> Self {
        let path = crate::pipeline_disk_cache::file_path();
        let file = path.map(|path| {
            let path = path.with_extension("pixels");
            let (launch, earlier, index) = match File::open(&path).ok().and_then(read_index) {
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
        let last = &file.last_drawn;
        if last.outputs.is_empty() {
            return;
        }
        let (index, used, pending, requested) = (
            &file.index,
            &mut file.used,
            &mut file.pending_write,
            &mut file.requested,
        );
        let mut request = |key: &LayerRasterCacheKey, surface: KeptSurface| {
            let key = disk_key(key);
            used.insert(key);
            if !index.contains_key(&key) && pending.insert(key) {
                requested.push(Requested { key, surface });
            }
        };
        if last.outputs.contains(key) {
            request(key, surface);
        }
        for inside in last.inside(key) {
            if let Some(surface) = kept(inside) {
                request(inside, surface);
            }
        }
    }

    // Forgets the outputs of a frame that submitted nothing: their targets
    // hold no drawn pixels.
    pub(crate) fn forget_unsubmitted(&mut self) {
        if let Some(file) = self.file.as_mut() {
            file.drawn.clear();
        }
    }

    // Whether outputs wait for a later frame: one that shows them again, or
    // one that collects their copies.
    pub(crate) fn awaits_frame(&self) -> bool {
        self.file
            .as_ref()
            .is_some_and(|file| !file.last_drawn.outputs.is_empty() || !file.reading.is_empty())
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
        let launch = self.launch;
        let pending = &mut self.pending_write;
        let copies: Vec<(KeptSurface, Reading)> = self
            .requested
            .drain(..)
            .filter_map(|Requested { key, surface }| {
                let Some(reading) = Reading::new(device, key, &surface, launch) else {
                    pending.remove(&key);
                    return None;
                };
                Some((surface, reading))
            })
            .collect();
        read_back_textures(
            device,
            queue,
            copies.iter().map(|(surface, reading)| TextureReadBack {
                source: &surface.target,
                origin: surface.origin,
                size: surface.size,
                buffer: &reading.buffer,
                bytes_per_row: reading.row,
                state: reading.state.clone(),
            }),
        );
        self.reading
            .extend(copies.into_iter().map(|(_, reading)| reading));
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
        if let Some(writer) = &self.writer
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

#[cfg(not(target_arch = "wasm32"))]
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
