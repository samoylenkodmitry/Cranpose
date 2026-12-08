//! GPU-compressed 11-bit Khronos `EAC-NV12` frames streamed straight to the headset GPU.
//!
//! Each frame holds a full-resolution `GL_COMPRESSED_R11_EAC` luma plane (`8` bytes per `4x4`
//! block) and a half-resolution `GL_COMPRESSED_RG11_EAC` chroma plane (`16` bytes per `4x4`
//! block), padded to 4-texel block boundaries. A 64-bit `dirty_bands` mask lets the headset upload
//! only the horizontal bands that changed since the previous frame.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
};

// Maximum frames waiting for the headset's frame loop before the oldest is evicted and recycled.
const MAX_QUEUED: usize = 4;
// Maximum recycled frame buffers retained to avoid unbounded heap growth across resizes.
const MAX_POOLED: usize = 6;
// Default height of one dirty band in luma rows (8 Y block rows and 4 UV block rows).
const DEFAULT_BAND_ROWS: u32 = 32;
// Bytes per 4x4 `GL_COMPRESSED_R11_EAC` luma block.
const Y_BLOCK_BYTES: usize = 8;
// Bytes per 4x4 `GL_COMPRESSED_RG11_EAC` chroma block.
const UV_BLOCK_BYTES: usize = 16;

const fn align_up(value: u32, align: u32) -> u32 {
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value.saturating_add(align - rem)
    }
}

/// One GPU-compressed 11-bit Khronos `EAC-NV12` picture ready for direct texture upload.
///
/// Both planes store complete block data for `width` by `height` pixels, padded on the right and
/// bottom to 4-texel EAC block boundaries. [`dirty_bands`](Self::dirty_bands) marks which
/// horizontal bands changed since the previous frame pushed to [`CompressedFrames`].
#[derive(Debug)]
pub struct CompressedFrame {
    width: u32,
    height: u32,
    y_blocks: Vec<u8>,
    uv_blocks: Vec<u8>,
    dirty_bands: u64,
    metadata: u64,
    full_range: bool,
    slot: usize,
}

impl CompressedFrame {
    /// Allocates a new zero-initialized frame for `width` by `height` pixels with all bands dirty.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            y_blocks: vec![0; Self::y_byte_len(width, height)],
            uv_blocks: vec![0; Self::uv_byte_len(width, height)],
            dirty_bands: Self::all_bands(height),
            metadata: 0,
            full_range: true,
            slot: 0,
        }
    }

    /// Padded 4-aligned dimensions of the `GL_COMPRESSED_R11_EAC` luma texture.
    pub const fn y_tex_size(width: u32, height: u32) -> (u32, u32) {
        (align_up(width, 4), align_up(height, 4))
    }

    /// Padded 4-aligned dimensions of the half-resolution `GL_COMPRESSED_RG11_EAC` chroma texture.
    pub const fn uv_tex_size(width: u32, height: u32) -> (u32, u32) {
        (
            align_up(width.div_ceil(2), 4),
            align_up(height.div_ceil(2), 4),
        )
    }

    /// Required byte length of the `GL_COMPRESSED_R11_EAC` luma plane.
    pub const fn y_byte_len(width: u32, height: u32) -> usize {
        let (w, h) = Self::y_tex_size(width, height);
        (w as usize / 4) * (h as usize / 4) * Y_BLOCK_BYTES
    }

    /// Required byte length of the `GL_COMPRESSED_RG11_EAC` chroma plane.
    pub const fn uv_byte_len(width: u32, height: u32) -> usize {
        let (w, h) = Self::uv_tex_size(width, height);
        (w as usize / 4) * (h as usize / 4) * UV_BLOCK_BYTES
    }

    /// Bytes per 4-row block stride of the luma plane.
    pub const fn y_block_row_bytes(width: u32) -> usize {
        (align_up(width, 4) as usize / 4) * Y_BLOCK_BYTES
    }

    /// Bytes per 4-row block stride of the half-resolution chroma plane.
    pub const fn uv_block_row_bytes(width: u32) -> usize {
        (align_up(width.div_ceil(2), 4) as usize / 4) * UV_BLOCK_BYTES
    }

    /// Height in luma pixels of one bit in [`dirty_bands`](Self::dirty_bands).
    ///
    /// Always a multiple of 8 luma rows so every band starts on both a Y and a UV 4x4 block row,
    /// and chosen so every row of `height` fits inside the 64 bits of a `u64`.
    pub const fn band_rows(height: u32) -> u32 {
        if height <= DEFAULT_BAND_ROWS * 64 {
            DEFAULT_BAND_ROWS
        } else {
            align_up(height.div_ceil(64), 8)
        }
    }

    /// Number of horizontal dirty bands covering `height` luma rows (at most 64).
    pub const fn band_count(height: u32) -> u32 {
        if height == 0 {
            0
        } else {
            height.div_ceil(Self::band_rows(height))
        }
    }

    /// Bitmask with every valid band bit set for `height`.
    pub const fn all_bands(height: u32) -> u64 {
        let count = Self::band_count(height);
        if count == 0 {
            0
        } else if count >= 64 {
            u64::MAX
        } else {
            (1_u64 << count) - 1
        }
    }

    /// Visible picture size `(width, height)` in luma pixels before block padding.
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Stable buffer-slot index assigned by [`CompressedFrames::acquire`], letting producers copy
    /// only bands that changed since this buffer was last filled.
    pub const fn slot(&self) -> usize {
        self.slot
    }

    /// Bitmask of horizontal bands modified in this frame.
    pub const fn dirty_bands(&self) -> u64 {
        self.dirty_bands
    }

    /// Sets the bitmask of horizontal bands modified in this frame.
    pub fn set_dirty_bands(&mut self, bands: u64) {
        self.dirty_bands = bands & Self::all_bands(self.height);
    }

    /// Caller-assigned metadata passed to the scene's `views` lookup (for example a frame index).
    pub const fn metadata(&self) -> u64 {
        self.metadata
    }

    /// Sets the metadata passed to the scene's `views` lookup.
    pub fn set_metadata(&mut self, metadata: u64) {
        self.metadata = metadata;
    }

    /// Whether luma and chroma use full range (`[0, 1]`) rather than studio video range.
    pub const fn full_range(&self) -> bool {
        self.full_range
    }

    /// Sets whether luma and chroma use full range (`true`) or studio video range (`false`).
    pub fn set_full_range(&mut self, full_range: bool) {
        self.full_range = full_range;
    }

    /// Read-only `GL_COMPRESSED_R11_EAC` luma blocks.
    pub fn y_blocks(&self) -> &[u8] {
        &self.y_blocks
    }

    /// Read-only `GL_COMPRESSED_RG11_EAC` chroma blocks.
    pub fn uv_blocks(&self) -> &[u8] {
        &self.uv_blocks
    }

    /// Mutable access to both `(y_blocks, uv_blocks)` planes at once.
    pub fn planes_mut(&mut self) -> (&mut [u8], &mut [u8]) {
        (&mut self.y_blocks, &mut self.uv_blocks)
    }

    fn resize_if_needed(&mut self, width: u32, height: u32) -> bool {
        if self.width == width && self.height == height {
            return false;
        }
        self.width = width;
        self.height = height;
        self.y_blocks.resize(Self::y_byte_len(width, height), 0);
        self.uv_blocks.resize(Self::uv_byte_len(width, height), 0);
        self.dirty_bands = Self::all_bands(height);
        true
    }
}

/// Bounded queue and recycling pool of [`CompressedFrame`] buffers shared between a decoder thread
/// and [`CompressedStreamedScene`](crate::CompressedStreamedScene).
///
/// Evicting an unread frame merges its [`dirty_bands`](CompressedFrame::dirty_bands) into the next
/// delivered frame so partial texture uploads never leave stale bands on screen. Two handles are
/// equal when they share the same queue.
#[derive(Clone, Debug, Default)]
pub struct CompressedFrames {
    shared: Arc<Mutex<QueueState>>,
}

#[derive(Debug, Default)]
struct QueueState {
    pending: VecDeque<CompressedFrame>,
    pool: Vec<CompressedFrame>,
    dropped_dirty: u64,
    dropped_size: Option<(u32, u32)>,
    next_slot: usize,
}

impl CompressedFrames {
    /// Creates an empty queue with no preallocated frame buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks out a recycled buffer sized for `(width, height)`, allocating one when the pool is
    /// empty.
    pub fn acquire(&self, width: u32, height: u32) -> CompressedFrame {
        let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        let match_idx = state
            .pool
            .iter()
            .rposition(|frame| frame.width == width && frame.height == height);
        if let Some(idx) = match_idx {
            let mut frame = state.pool.swap_remove(idx);
            frame.dirty_bands = CompressedFrame::all_bands(height);
            return frame;
        }
        if let Some(mut frame) = state.pool.pop() {
            frame.resize_if_needed(width, height);
            return frame;
        }
        let slot = state.next_slot;
        state.next_slot += 1;
        drop(state);
        let mut frame = CompressedFrame::new(width, height);
        frame.slot = slot;
        frame
    }

    /// Enqueues a completed frame. When the queue is full, evicts and recycles the oldest unread
    /// frame while preserving its dirty bands for the next consumer read.
    pub fn push(&self, frame: CompressedFrame) {
        let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if state.pending.len() >= MAX_QUEUED
            && let Some(evicted) = state.pending.pop_front()
        {
            note_dropped(&mut state, evicted.size(), evicted.dirty_bands);
            return_to_pool(&mut state.pool, evicted);
        }
        state.pending.push_back(frame);
    }

    /// Takes the oldest waiting frame, merging in dirty bands from any evicted frames.
    pub fn next_frame(&self) -> Option<CompressedFrame> {
        let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        let mut frame = state.pending.pop_front()?;
        let extra = match state.dropped_size {
            Some(size) if size == frame.size() => state.dropped_dirty,
            Some(_) => u64::MAX,
            None => 0,
        };
        state.dropped_dirty = 0;
        state.dropped_size = None;
        drop(state);
        frame.dirty_bands = (frame.dirty_bands | extra) & CompressedFrame::all_bands(frame.height);
        Some(frame)
    }

    /// Returns a consumed or skipped frame buffer to the pool for zero-allocation reuse.
    pub fn recycle(&self, frame: CompressedFrame) {
        let mut state = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        return_to_pool(&mut state.pool, frame);
    }

    /// Drops and recycles every waiting frame, forcing a full upload on the next frame.
    pub fn clear(&self) {
        self.shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

impl QueueState {
    fn clear(&mut self) {
        while let Some(frame) = self.pending.pop_front() {
            note_dropped(self, frame.size(), u64::MAX);
            return_to_pool(&mut self.pool, frame);
        }
    }
}

fn note_dropped(state: &mut QueueState, size: (u32, u32), dirty: u64) {
    match state.dropped_size {
        Some(prev) if prev == size => state.dropped_dirty |= dirty,
        Some(_) => {
            state.dropped_dirty = u64::MAX;
            state.dropped_size = Some(size);
        }
        None => {
            state.dropped_dirty = dirty;
            state.dropped_size = Some(size);
        }
    }
}

fn return_to_pool(pool: &mut Vec<CompressedFrame>, frame: CompressedFrame) {
    if pool.len() < MAX_POOLED {
        pool.push(frame);
    }
}

impl PartialEq for CompressedFrames {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

#[cfg(test)]
#[path = "tests/compressed_frames_tests.rs"]
mod tests;
