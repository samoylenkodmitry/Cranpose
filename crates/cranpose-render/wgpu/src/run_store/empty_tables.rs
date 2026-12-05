// Empty stand-in GPU buffers for run tables (brush, stop, placement) so solid
// runs bind shared zeroed placeholders without allocating per-run pages.

use super::{
    BRUSH_BUFFER, BUFFER_COUNT, ELEMENT_SIZES, LABELS, PLACEMENT_BUFFER, RunBufferMode,
    STOP_BUFFER, buffer_usage,
};
use crate::frame_graph::{UploadMode, create_filled_buffer};

pub(crate) struct EmptyRunTables {
    buffers: [Option<wgpu::Buffer>; BUFFER_COUNT],
}

impl EmptyRunTables {
    pub(super) fn new(device: &wgpu::Device, mode: RunBufferMode, upload: UploadMode) -> Self {
        let buffers = std::array::from_fn(|index| {
            matches!(index, BRUSH_BUFFER | STOP_BUFFER | PLACEMENT_BUFFER).then(|| {
                create_filled_buffer(
                    device,
                    upload,
                    LABELS[index],
                    buffer_usage(mode, index),
                    &vec![0; ELEMENT_SIZES[index]],
                )
            })
        });
        Self { buffers }
    }

    pub(crate) fn buffer(&self, index: usize) -> &wgpu::Buffer {
        self.buffers[index]
            .as_ref()
            .expect("the brush, stop and placement tables have empty stand-ins")
    }
}
