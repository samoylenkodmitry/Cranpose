// Copies out of textures outside any pass: into other textures, with their
// count, and into buffers the CPU reads.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use super::{FrameCommandStats, note_texture_copy, note_upload_write};
use crate::offscreen::OffscreenTarget;

/// A region of one texture copied texel for texel into another of a
/// copy-compatible format, outside any pass.
#[derive(Clone, Copy)]
pub(crate) struct TextureRegionCopy<'a> {
    pub(crate) source: &'a OffscreenTarget,
    pub(crate) source_origin: [u32; 2],
    pub(crate) dest: &'a OffscreenTarget,
    pub(crate) dest_origin: [u32; 2],
    pub(crate) size: [u32; 2],
}

/// Whether a region can be copied between the two textures: their formats
/// are equal up to the sRGB suffix.
pub(crate) fn copy_compatible(a: &OffscreenTarget, b: &OffscreenTarget) -> bool {
    a.format().remove_srgb_suffix() == b.format().remove_srgb_suffix()
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TextureCopyStats {
    pub(super) count: u32,
    pub(super) pixels: u64,
}

impl TextureCopyStats {
    pub(super) fn note(&mut self, size: [u32; 2]) {
        self.count = self.count.saturating_add(1);
        self.pixels = self
            .pixels
            .saturating_add(u64::from(size[0]) * u64::from(size[1]));
    }
}

fn texel_copy_info(target: &OffscreenTarget, origin: [u32; 2]) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture: target.texture(),
        mip_level: 0,
        origin: wgpu::Origin3d {
            x: origin[0],
            y: origin[1],
            z: 0,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

pub(super) fn encode_texture_region_copy(
    encoder: &mut wgpu::CommandEncoder,
    copy: TextureRegionCopy<'_>,
) {
    encoder.copy_texture_to_texture(
        texel_copy_info(copy.source, copy.source_origin),
        texel_copy_info(copy.dest, copy.dest_origin),
        wgpu::Extent3d {
            width: copy.size[0],
            height: copy.size[1],
            depth_or_array_layers: 1,
        },
    );
    note_texture_copy(copy.size);
}

// A texture filled from a byte range of a COPY_SRC buffer outside any pass.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct BufferToTextureCopy<'a> {
    pub(crate) buffer: &'a wgpu::Buffer,
    pub(crate) offset: u64,
    pub(crate) bytes_per_row: u32,
    pub(crate) rows_per_image: u32,
    pub(crate) dest: &'a OffscreenTarget,
    pub(crate) size: [u32; 2],
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn encode_buffer_to_texture_copy(
    encoder: &mut wgpu::CommandEncoder,
    copy: BufferToTextureCopy<'_>,
) {
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: copy.buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: copy.offset,
                bytes_per_row: Some(copy.bytes_per_row),
                rows_per_image: Some(copy.rows_per_image),
            },
        },
        texel_copy_info(copy.dest, [0, 0]),
        wgpu::Extent3d {
            width: copy.size[0],
            height: copy.size[1],
            depth_or_array_layers: 1,
        },
    );
    note_texture_copy(copy.size);
}

// Writes `data` to `destination`, counted as one upload write of the frame.
pub(crate) fn upload_texture(
    queue: &wgpu::Queue,
    destination: wgpu::TexelCopyTextureInfo<'_>,
    data: &[u8],
    data_layout: wgpu::TexelCopyBufferLayout,
    size: wgpu::Extent3d,
) -> FrameCommandStats {
    queue.write_texture(destination, data, data_layout, size);
    note_upload_write();
    FrameCommandStats {
        upload_bytes: data.len() as u64,
        ..FrameCommandStats::default()
    }
}

// A texture region copied into a buffer the CPU reads.
pub(crate) struct TextureReadBack<'a> {
    pub(crate) source: &'a OffscreenTarget,
    pub(crate) origin: [u32; 2],
    pub(crate) size: [u32; 2],
    pub(crate) buffer: &'a wgpu::Buffer,
    pub(crate) bytes_per_row: u32,
    pub(crate) state: ReadBackState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadBackStatus {
    // the copy has not finished on the GPU
    Pending,
    // the buffer is mapped and holds the texture
    Readable,
    // the map failed
    Lost,
}

// Where a read back stands, shared with the callback of its map.
#[derive(Clone, Default)]
pub(crate) struct ReadBackState(Arc<AtomicU8>);

const PENDING: u8 = 0;
const READABLE: u8 = 1;
const LOST: u8 = 2;

impl ReadBackState {
    pub(crate) fn status(&self) -> ReadBackStatus {
        match self.0.load(Ordering::Acquire) {
            PENDING => ReadBackStatus::Pending,
            READABLE => ReadBackStatus::Readable,
            _ => ReadBackStatus::Lost,
        }
    }
}

// Copies whole textures into buffers the CPU reads, in a submit of their
// own; each buffer maps once its copy is done.
pub(crate) fn read_back_textures<'a>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    reads: impl IntoIterator<Item = TextureReadBack<'a>>,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Texture Read Back"),
    });
    for read in reads {
        let size = wgpu::Extent3d {
            width: read.size[0],
            height: read.size[1],
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_buffer(
            texel_copy_info(read.source, read.origin),
            wgpu::TexelCopyBufferInfo {
                buffer: read.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(read.bytes_per_row),
                    rows_per_image: Some(size.height),
                },
            },
            size,
        );
        let state = read.state;
        encoder.map_buffer_on_submit(read.buffer, wgpu::MapMode::Read, .., move |result| {
            let status = if result.is_ok() { READABLE } else { LOST };
            state.0.store(status, Ordering::Release);
        });
    }
    queue.submit([encoder.finish()]);
}
