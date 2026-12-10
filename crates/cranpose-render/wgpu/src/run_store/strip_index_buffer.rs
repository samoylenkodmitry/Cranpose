use cranpose_ui_graphics::strip_index_pattern;

use crate::frame_graph::{UploadMode, create_filled_buffer};

/// The index buffer every draw at one band class instances over: the
/// class's strip pattern, once.
#[derive(Default)]
pub(super) struct StripIndexBuffer {
    pub(super) buffer: Option<wgpu::Buffer>,
}

impl StripIndexBuffer {
    pub(super) fn ensure(&mut self, device: &wgpu::Device, upload: UploadMode, segments: u32) {
        if self.buffer.is_some() {
            return;
        }
        let indices: Vec<u32> = strip_index_pattern(segments).collect();
        self.buffer = Some(create_filled_buffer(
            device,
            upload,
            "Run Strip Indices",
            wgpu::BufferUsages::INDEX,
            bytemuck::cast_slice(&indices),
        ));
    }
}
