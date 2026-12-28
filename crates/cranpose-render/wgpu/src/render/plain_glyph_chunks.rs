use std::ops::Range;

use super::{GlyphDrawCmd, GlyphInstance};

#[derive(Clone, Copy)]
pub(crate) struct PlainChunksMark {
    buffers: usize,
    slices: usize,
    cmd_ranges: usize,
    len: usize,
}

pub(crate) struct PlainGlyphUpload {
    pub(crate) buffers: Vec<Vec<GlyphInstance>>,
    pub(crate) slices: Vec<(usize, Range<usize>)>,
    pub(crate) len: usize,
}

#[derive(Default)]
pub(crate) struct PlainGlyphChunks {
    buffers: Vec<Vec<GlyphInstance>>,
    slices: Vec<(usize, Range<usize>)>,
    cmd_ranges: Vec<Range<usize>>,
    len: usize,
}

impl PlainGlyphChunks {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub(crate) fn mark(&self) -> PlainChunksMark {
        PlainChunksMark {
            buffers: self.buffers.len(),
            slices: self.slices.len(),
            cmd_ranges: self.cmd_ranges.len(),
            len: self.len,
        }
    }

    pub(crate) fn truncate(&mut self, mark: PlainChunksMark) {
        self.buffers.truncate(mark.buffers);
        self.slices.truncate(mark.slices);
        self.cmd_ranges.truncate(mark.cmd_ranges);
        self.len = mark.len;
    }

    pub(crate) fn push_buffers(&mut self, mut buffers: Vec<Vec<GlyphInstance>>) -> usize {
        let base = self.buffers.len();
        self.buffers.append(&mut buffers);
        base
    }

    pub(crate) fn push_buffer(&mut self, buffer: Vec<GlyphInstance>) -> usize {
        let index = self.buffers.len();
        self.buffers.push(buffer);
        index
    }

    pub(crate) fn append_to_buffer(&mut self, buffer: usize, items: &[GlyphInstance]) -> usize {
        let start = self.buffers[buffer].len();
        self.buffers[buffer].extend_from_slice(items);
        let end = self.buffers[buffer].len();
        self.push_slice(buffer, start..end)
    }

    pub(crate) fn push_slice(&mut self, buffer: usize, range: Range<usize>) -> usize {
        let base = self.len;
        let added = range.len();
        if added > 0 {
            self.slices.push((buffer, range));
            self.len += added;
        }
        base
    }

    pub(crate) fn push_cmd_range(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.cmd_ranges.push(range);
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &GlyphInstance> {
        self.slices
            .iter()
            .flat_map(|(buffer, range)| self.buffers[*buffer][range.clone()].iter())
    }

    pub(crate) fn take_for_upload(&mut self) -> PlainGlyphUpload {
        PlainGlyphUpload {
            buffers: std::mem::take(&mut self.buffers),
            slices: std::mem::take(&mut self.slices),
            len: std::mem::take(&mut self.len),
        }
    }

    #[inline]
    pub(crate) fn finalize(&mut self, plain_len: usize, cmds: &mut [GlyphDrawCmd]) {
        if !self.cmd_ranges.is_empty() {
            self.finalize_cold(plain_len, cmds);
        }
    }

    #[cold]
    #[inline(never)]
    fn finalize_cold(&mut self, plain_len: usize, cmds: &mut [GlyphDrawCmd]) {
        for range in self.cmd_ranges.drain(..) {
            for cmd in &mut cmds[range] {
                cmd.move_quads(0, plain_len);
            }
        }
    }

    #[inline]
    pub(crate) fn clear(&mut self) {
        if self.len != 0 || !self.buffers.is_empty() || !self.cmd_ranges.is_empty() {
            self.clear_cold();
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_cold(&mut self) {
        self.buffers.clear();
        self.slices.clear();
        self.cmd_ranges.clear();
        self.len = 0;
    }

    #[inline]
    pub(crate) fn end_frame(&mut self) {
        if self.buffers.capacity() > 0
            || self.slices.capacity() > 0
            || self.cmd_ranges.capacity() > 0
            || self.len != 0
        {
            self.end_frame_cold();
        }
    }

    #[cold]
    #[inline(never)]
    fn end_frame_cold(&mut self) {
        self.clear_cold();
        self.buffers.shrink_to_fit();
        self.slices.shrink_to_fit();
        self.cmd_ranges.shrink_to_fit();
    }
}
