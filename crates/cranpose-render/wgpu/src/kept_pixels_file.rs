// The file that keeps the outputs of shader layers between launches, and
// the thread that writes it.
//
// The file holds a header (MAGIC, the file key, the launch that wrote it)
// and then entries up to its end. Each entry holds its key, format, width,
// height, the last launch that used it, its length and its pixels. A later
// entry under a key replaces an earlier one.

#[cfg(not(target_arch = "wasm32"))]
use std::{
    cmp::Reverse,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread::JoinHandle,
};
use std::{
    hash::{Hash, Hasher},
    io::{Read, Write},
};

use cranpose_core::collections::map::{HashMap, HashSet};
use cranpose_ui_graphics::FxHasher;
#[cfg(not(target_arch = "wasm32"))]
use web_time::{Duration, Instant};

const MAGIC: &[u8; 4] = b"CKP2";
const HEADER_BYTES: usize = 4 + 8 + 4;
const HEAD_BYTES: usize = 8 + 8 + 4 + 4 + 4 + 4;
// How many launches an output stays on disk after the last that used it.
#[cfg(target_os = "ios")]
const KEPT_LAUNCHES: u32 = 24;
#[cfg(not(target_os = "ios"))]
const KEPT_LAUNCHES: u32 = 32;
// Browser IndexedDB pixel budget so web caches stay well inside mobile quotas.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) const WEB_MOST_BYTES: u64 = 32 << 20;
// The most bytes of pixels the file keeps: the in-RAM index is only 32 B per
// entry and compaction streams in 64 KB chunks, so a 160 MB disk budget on iOS
// keeps multi-theme/material sets warm without extra memory pressure.
#[cfg(all(not(target_arch = "wasm32"), target_os = "ios"))]
const MOST_BYTES: u64 = 160 << 20;
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "ios")))]
const MOST_BYTES: u64 = 192 << 20;
// Streaming copy chunk size during replacement so 7 MB 3x scene textures never
// allocate a multi-megabyte heap Vec on the background writer thread.
#[cfg(not(target_arch = "wasm32"))]
const COPY_CHUNK_BYTES: usize = 64 * 1024;
// How long drawn outputs pause before the file takes them, and the longest a
// steady stream of draws waits before flushing so same-launch evictions hit disk.
#[cfg(not(target_arch = "wasm32"))]
const QUIET: Duration = Duration::from_millis(350);
#[cfg(not(target_arch = "wasm32"))]
const MAX_BATCH_WAIT: Duration = Duration::from_millis(700);
// Exit the background writer thread after it sits quiet post-flush so idle apps
// release its OS stack and thread-local allocator magazine; later writes respawn it.
#[cfg(not(target_arch = "wasm32"))]
const IDLE_EXIT: Duration = Duration::from_secs(1);

// Only one writer reads and writes a file at a time.
#[cfg(not(target_arch = "wasm32"))]
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy)]
pub(crate) struct Head {
    pub(crate) key: u64,
    pub(crate) format: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) last: u32,
    pub(crate) len: u32,
}

// An entry of the file and where its pixels start.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct Indexed {
    pub(crate) head: Head,
    pub(crate) offset: u64,
}

pub(crate) struct Drawn {
    pub(crate) head: Head,
    pub(crate) bytes: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
enum Message {
    Batch {
        drawn: Vec<Drawn>,
        // every key the launch used so far
        used: HashSet<u64>,
    },
    // Flushes any buffered outputs at once and signals completion.
    #[cfg(test)]
    Flush(mpsc::Sender<()>),
}

// What a completed write made readable on disk during this launch.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum Published {
    Replaced {
        file: File,
        index: HashMap<u64, Indexed>,
    },
    Appended(Vec<(u64, Indexed)>),
}

// The thread that writes what a launch draws into its file.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Writer {
    path: PathBuf,
    launch: u32,
    most_bytes: u64,
    total: Option<u64>,
    messages: Option<mpsc::Sender<Message>>,
    publish_tx: mpsc::Sender<Published>,
    published: mpsc::Receiver<Published>,
    thread: Option<JoinHandle<Option<u64>>>,
}

// The file's key: its layout, the framework's shaders and this crate's
// version, as the pipeline cache keys its file.
fn file_key() -> u64 {
    let mut hasher = FxHasher::default();
    MAGIC.hash(&mut hasher);
    hasher.write_u64(cranpose_ui_graphics::framework_shaders::SOURCES_KEY);
    hasher.write(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.finish()
}

/// Identifies the current build's framework shaders and cache layout so web
/// hosts can version browser-stored first-screen pipelines and kept pixels.
pub fn kept_pixels_build_key() -> u64 {
    file_key()
}

// Decodes a complete `CKP2` pixel-cache blob stored in browser persistence.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn decode_blob(bytes: &[u8]) -> Option<(u32, HashMap<u64, Drawn>)> {
    let mut cursor = std::io::Cursor::new(bytes);
    let launch = read_header(&mut cursor)?;
    let mut entries = HashMap::default();
    while let Some(head) = read_head(&mut cursor) {
        let pos = usize::try_from(cursor.position()).ok()?;
        let len = head.len as usize;
        let end = pos.checked_add(len)?;
        let Some(slice) = bytes.get(pos..end) else {
            break;
        };
        entries.insert(
            head.key,
            Drawn {
                head,
                bytes: slice.to_vec(),
            },
        );
        cursor.set_position(end as u64);
    }
    Some((launch, entries))
}

// Encodes `entries` into a `CKP2` blob bounded by `most_bytes`, keeping the
// most recently used outputs within `KEPT_LAUNCHES`.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn encode_blob(
    launch: u32,
    most_bytes: u64,
    entries: &HashMap<u64, Drawn>,
    used: &HashSet<u64>,
) -> Vec<u8> {
    let mut ordered: Vec<(Head, &[u8])> = entries
        .values()
        .map(|entry| {
            let mut head = entry.head;
            if used.contains(&head.key) {
                head.last = launch;
            }
            (head, entry.bytes.as_slice())
        })
        .filter(|(head, _)| launch.wrapping_sub(head.last) < KEPT_LAUNCHES)
        .collect();
    cranpose_ui_graphics::shared_sort::sort_by(&mut ordered, |(a, _), (b, _)| {
        (launch.wrapping_sub(a.last), a.key).cmp(&(launch.wrapping_sub(b.last), b.key))
    });
    let mut out = Vec::with_capacity(HEADER_BYTES);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&file_key().to_le_bytes());
    out.extend_from_slice(&launch.to_le_bytes());
    let mut total = 0_u64;
    for (head, bytes) in ordered {
        let len = u64::from(head.len);
        if total + len > most_bytes {
            continue;
        }
        if write_entry(&mut out, head, bytes).is_ok() {
            total += len;
        }
    }
    out
}

// The launch that wrote `file` and where the last entry under each key
// lies, or none when its layout or version differ.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_index(file: File) -> Option<(u32, File, HashMap<u64, Indexed>)> {
    let end = file.metadata().ok()?.len();
    let mut reader = BufReader::new(file);
    let launch = read_header(&mut reader)?;
    let mut index = HashMap::default();
    let mut offset = HEADER_BYTES as u64;
    while let Some(head) = read_head(&mut reader) {
        offset += HEAD_BYTES as u64;
        let len = u64::from(head.len);
        if offset + len > end || reader.seek_relative(i64::from(head.len)).is_err() {
            break;
        }
        index.insert(head.key, Indexed { head, offset });
        offset += len;
    }
    Some((launch, reader.into_inner(), index))
}

fn read_header(reader: &mut impl Read) -> Option<u32> {
    let mut header = [0; HEADER_BYTES];
    reader.read_exact(&mut header).ok()?;
    let (magic, rest) = header.split_first_chunk::<4>()?;
    let (key, launch) = rest.split_first_chunk::<8>()?;
    if magic != MAGIC || u64::from_le_bytes(*key) != file_key() {
        return None;
    }
    Some(u32::from_le_bytes(launch.try_into().ok()?))
}

fn read_head(reader: &mut impl Read) -> Option<Head> {
    let mut bytes = [0; HEAD_BYTES];
    reader.read_exact(&mut bytes).ok()?;
    let word =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let long = |at: usize| u64::from(word(at)) | u64::from(word(at + 4)) << 32;
    Some(Head {
        key: long(0),
        format: long(8),
        width: word(16),
        height: word(20),
        last: word(24),
        len: word(28),
    })
}

fn write_entry_head(writer: &mut impl Write, head: Head) -> std::io::Result<()> {
    writer.write_all(&head.key.to_le_bytes())?;
    writer.write_all(&head.format.to_le_bytes())?;
    writer.write_all(&head.width.to_le_bytes())?;
    writer.write_all(&head.height.to_le_bytes())?;
    writer.write_all(&head.last.to_le_bytes())?;
    writer.write_all(&head.len.to_le_bytes())
}

fn write_entry(writer: &mut impl Write, head: Head, bytes: &[u8]) -> std::io::Result<()> {
    write_entry_head(writer, head)?;
    writer.write_all(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_entry_streaming(
    src: &mut File,
    dst: &mut impl Write,
    head: Head,
    buf: &mut [u8],
) -> std::io::Result<()> {
    write_entry_head(dst, head)?;
    let mut remaining = head.len as usize;
    while remaining > 0 {
        let step = remaining.min(buf.len());
        src.read_exact(&mut buf[..step])?;
        dst.write_all(&buf[..step])?;
        remaining -= step;
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
impl Writer {
    // A thread that writes `launch`'s outputs into the file at `path`.
    pub(crate) fn spawn(path: PathBuf, launch: u32) -> Option<Self> {
        Self::spawn_with_limit(path, launch, MOST_BYTES)
    }

    fn spawn_with_limit(path: PathBuf, launch: u32, most_bytes: u64) -> Option<Self> {
        let (publish_tx, published) = mpsc::channel();
        let mut writer = Self {
            path,
            launch,
            most_bytes,
            total: None,
            messages: None,
            publish_tx,
            published,
            thread: None,
        };
        writer.spawn_thread().then_some(writer)
    }

    fn spawn_thread(&mut self) -> bool {
        let (messages, received) = mpsc::channel();
        let path = self.path.clone();
        let launch = self.launch;
        let most_bytes = self.most_bytes;
        let initial_total = self.total;
        let publish_tx = self.publish_tx.clone();
        let thread = std::thread::Builder::new()
            .name("kept-pixels".into())
            .spawn(move || {
                run(
                    &path,
                    launch,
                    most_bytes,
                    initial_total,
                    &received,
                    &publish_tx,
                )
            });
        match thread {
            Ok(thread) => {
                self.messages = Some(messages);
                self.thread = Some(thread);
                true
            }
            Err(error) => {
                log::warn!("[kept-pixels] writer: {error}");
                false
            }
        }
    }

    // Reaps the background thread instantaneously once it has exited after idle.
    pub(crate) fn reap_finished(&mut self) {
        if self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            self.messages = None;
            if let Some(thread) = self.thread.take() {
                match thread.join() {
                    Ok(total) => self.total = total,
                    Err(_) => log::warn!("[kept-pixels] the writer panicked"),
                }
            }
        }
    }

    // Hands `drawn` to the file, with every key the launch `used` so far.
    pub(crate) fn send(&mut self, drawn: Vec<Drawn>, used: HashSet<u64>) -> bool {
        self.reap_finished();
        if self.messages.is_none() && !self.spawn_thread() {
            return false;
        }
        let mut msg = Message::Batch { drawn, used };
        if let Some(messages) = &self.messages {
            match messages.send(msg) {
                Ok(()) => return true,
                Err(mpsc::SendError(returned)) => {
                    msg = returned;
                }
            }
        }
        // Thread raced with `IDLE_EXIT`; reap it and respawn once.
        self.messages = None;
        if let Some(thread) = self.thread.take() {
            match thread.join() {
                Ok(total) => self.total = total,
                Err(_) => log::warn!("[kept-pixels] the writer panicked"),
            }
        }
        if !self.spawn_thread() {
            return false;
        }
        if let Some(messages) = &self.messages
            && messages.send(msg).is_ok()
        {
            return true;
        }
        log::warn!("[kept-pixels] the writer stopped");
        false
    }

    // Drains the next completed write published by the writer thread.
    pub(crate) fn try_recv_published(&self) -> Option<Published> {
        self.published.try_recv().ok()
    }

    // Waits until every batch sent so far is flushed and published.
    #[cfg(test)]
    pub(crate) fn flush(&self) {
        let Some(messages) = &self.messages else {
            return;
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        if messages.send(Message::Flush(ack_tx)).is_ok() {
            let _flushed = ack_rx.recv();
        }
    }

    // Waits up to `timeout` for pending batches to flush, returning whether
    // the writer completed before the deadline.
    #[cfg(test)]
    pub(crate) fn flush_timeout(&self, timeout: Duration) -> bool {
        let Some(messages) = &self.messages else {
            return true;
        };
        let (ack_tx, ack_rx) = mpsc::channel();
        if messages.send(Message::Flush(ack_tx)).is_err() {
            return true;
        }
        ack_rx.recv_timeout(timeout).is_ok()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Writer {
    // Writes what is left at once and waits for it, so the next launch
    // finds it.
    fn drop(&mut self) {
        self.messages = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::warn!("[kept-pixels] the writer panicked");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_batch(
    path: &Path,
    launch: u32,
    most_bytes: u64,
    total: Option<u64>,
    batch: Vec<Drawn>,
    used: &HashSet<u64>,
    publish: &mpsc::Sender<Published>,
) -> Option<u64> {
    let bytes: u64 = batch.iter().map(|entry| u64::from(entry.head.len)).sum();
    let written = {
        let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        match total {
            Some(current) if current + bytes <= most_bytes => {
                match append(path, current, most_bytes, batch) {
                    Ok((written, entries)) => Ok((written, Published::Appended(entries))),
                    Err(error) => {
                        log::warn!("[kept-pixels] append {path:?}: {error}");
                        Err(error)
                    }
                }
            }
            _ => replace(path, launch, most_bytes, batch, used),
        }
    };
    match written {
        Ok((Written { outputs, total }, published)) => {
            log::info!("[kept-pixels] wrote {outputs} outputs, {total} B of pixels");
            drop(publish.send(published));
            Some(total)
        }
        Err(error) => {
            log::warn!("[kept-pixels] write {path:?}: {error}");
            None
        }
    }
}

// Writes each burst of drawn outputs once it pauses (or when flushed): the
// launch's first write replaces the file with its outputs and the kept ones; a
// later write adds its outputs at the file's end while they fit, and replaces
// the file again when they do not, so older outputs make room for them.
#[cfg(not(target_arch = "wasm32"))]
fn run(
    path: &Path,
    launch: u32,
    most_bytes: u64,
    initial_total: Option<u64>,
    messages: &mpsc::Receiver<Message>,
    publish: &mpsc::Sender<Published>,
) -> Option<u64> {
    // the bytes of pixels in the file, once this launch replaced it
    let mut total = initial_total;
    let mut drawn: Vec<Drawn> = Vec::new();
    let mut used = HashSet::default();
    #[cfg(test)]
    let mut flushes: Vec<mpsc::Sender<()>> = Vec::new();
    loop {
        if drawn.is_empty() {
            match messages.recv_timeout(IDLE_EXIT) {
                Ok(Message::Batch {
                    drawn: batch,
                    used: batch_used,
                }) => {
                    drawn = batch;
                    used = batch_used;
                }
                #[cfg(test)]
                Ok(Message::Flush(ack)) => {
                    let _sent = ack.send(());
                    continue;
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return total,
            }
        }
        let deadline = Instant::now() + MAX_BATCH_WAIT;
        let closed = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break false;
            }
            match messages.recv_timeout(QUIET.min(remaining)) {
                Ok(Message::Batch {
                    drawn: batch,
                    used: batch_used,
                }) => {
                    drawn.extend(batch);
                    used = batch_used;
                }
                #[cfg(test)]
                Ok(Message::Flush(ack)) => {
                    flushes.push(ack);
                    break false;
                }
                Err(RecvTimeoutError::Timeout) => break false,
                Err(RecvTimeoutError::Disconnected) => break true,
            }
        };
        let batch = std::mem::take(&mut drawn);
        total = write_batch(path, launch, most_bytes, total, batch, &used, publish);
        #[cfg(test)]
        for ack in flushes.drain(..) {
            let _sent = ack.send(());
        }
        if closed {
            return total;
        }
    }
}

// What a write put into the file.
#[cfg(not(target_arch = "wasm32"))]
struct Written {
    // the drawn outputs it took
    outputs: usize,
    // the bytes of pixels the file then holds
    total: u64,
}

#[cfg(not(target_arch = "wasm32"))]
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

// A sibling staging path unique to this process and call, so concurrent
// atomic writes to `path` never collide before rename.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn unique_temp_path(path: &Path) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or("cache");
    path.with_file_name(format!("{name}.{pid}.{seq}.tmp"))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_replacement_file(
    tmp: &Path,
    path: &Path,
    launch: u32,
    most_bytes: u64,
    drawn: Vec<Drawn>,
    used: &HashSet<u64>,
) -> std::io::Result<(Written, Published)> {
    let mut writer = BufWriter::new(File::create(tmp)?);
    writer.write_all(MAGIC)?;
    writer.write_all(&file_key().to_le_bytes())?;
    writer.write_all(&launch.to_le_bytes())?;
    let fresh: HashSet<u64> = drawn.iter().map(|entry| entry.head.key).collect();
    let mut offset = HEADER_BYTES as u64;
    let (written, written_entries) = write_drawn(&mut writer, 0, most_bytes, &mut offset, drawn)?;
    let mut index: HashMap<u64, Indexed> = written_entries.into_iter().collect();
    let mut total = written.total;
    if let Some((_, mut earlier, earlier_index)) = File::open(path).ok().and_then(read_index) {
        let mut chunk = vec![0u8; COPY_CHUNK_BYTES];
        for Indexed { head, offset: src } in kept_order(earlier_index, &fresh, used, launch) {
            let len = u64::from(head.len);
            if total + len > most_bytes {
                continue;
            }
            earlier.seek(SeekFrom::Start(src))?;
            copy_entry_streaming(&mut earlier, &mut writer, head, &mut chunk)?;
            offset += HEAD_BYTES as u64;
            index.insert(head.key, Indexed { head, offset });
            offset += len;
            total += len;
        }
    }
    writer.into_inner()?.sync_all()?;
    std::fs::rename(tmp, path)?;
    let readable = File::open(path)?;
    Ok((
        Written {
            outputs: written.outputs,
            total,
        },
        Published::Replaced {
            file: readable,
            index,
        },
    ))
}

// Replaces the file with `drawn` and with the outputs it kept that this
// launch `used` or drew, or that a recent launch used, the most recent
// first while they fit.
#[cfg(not(target_arch = "wasm32"))]
fn replace(
    path: &Path,
    launch: u32,
    most_bytes: u64,
    drawn: Vec<Drawn>,
    used: &HashSet<u64>,
) -> std::io::Result<(Written, Published)> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = unique_temp_path(path);
    let result = write_replacement_file(&tmp, path, launch, most_bytes, drawn, used);
    if result.is_err() {
        drop(std::fs::remove_file(&tmp));
    }
    result
}

// The entries of the file that `launch` keeps beside its `fresh` outputs:
// those a recent launch used, the most recent first.
#[cfg(not(target_arch = "wasm32"))]
fn kept_order(
    index: HashMap<u64, Indexed>,
    fresh: &HashSet<u64>,
    used: &HashSet<u64>,
    launch: u32,
) -> Vec<Indexed> {
    let mut kept: Vec<Indexed> = index
        .into_values()
        .filter(|indexed| !fresh.contains(&indexed.head.key))
        .map(|mut indexed| {
            if used.contains(&indexed.head.key) {
                indexed.head.last = launch;
            }
            indexed
        })
        .filter(|indexed| launch.wrapping_sub(indexed.head.last) < KEPT_LAUNCHES)
        .collect();
    cranpose_ui_graphics::shared_sort::sort_by(&mut kept, |a, b| {
        (launch.wrapping_sub(a.head.last), Reverse(a.offset))
            .cmp(&(launch.wrapping_sub(b.head.last), Reverse(b.offset)))
    });
    kept
}

// Adds `drawn` at the end of the file, which holds `total` bytes of pixels.
#[cfg(not(target_arch = "wasm32"))]
fn append(
    path: &Path,
    total: u64,
    most_bytes: u64,
    drawn: Vec<Drawn>,
) -> std::io::Result<(Written, Vec<(u64, Indexed)>)> {
    let file = OpenOptions::new().append(true).open(path)?;
    let mut offset = file.metadata()?.len();
    let mut writer = BufWriter::new(file);
    let (written, appended) = write_drawn(&mut writer, total, most_bytes, &mut offset, drawn)?;
    writer.into_inner()?.sync_all()?;
    Ok((written, appended))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_drawn(
    writer: &mut BufWriter<File>,
    mut total: u64,
    most_bytes: u64,
    offset: &mut u64,
    drawn: Vec<Drawn>,
) -> std::io::Result<(Written, Vec<(u64, Indexed)>)> {
    let mut outputs = 0;
    let mut entries = Vec::with_capacity(drawn.len());
    for entry in drawn {
        let len = u64::from(entry.head.len);
        if total + len <= most_bytes {
            write_entry(writer, entry.head, &entry.bytes)?;
            *offset += HEAD_BYTES as u64;
            entries.push((
                entry.head.key,
                Indexed {
                    head: entry.head,
                    offset: *offset,
                },
            ));
            *offset += len;
            total += len;
            outputs += 1;
        }
    }
    Ok((Written { outputs, total }, entries))
}

#[cfg(test)]
#[path = "tests/kept_pixels_file_tests.rs"]
mod tests;
