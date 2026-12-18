use super::{RECORD_CHUNK, TABLE_COUNT};

/// The run-table binding mode the device supports: storage buffers hold a
/// recording whole and draw wide arcs as bands; the uniform fallback (the
/// WebGL floor) draws every run from fixed-size chunks as quads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RunBufferMode {
    pub(crate) storage: bool,
    pub(crate) trig_fill: bool,
}

impl RunBufferMode {
    pub(crate) fn for_device(device: &wgpu::Device, downlevel: wgpu::DownlevelFlags) -> Self {
        Self::select(&device.limits(), downlevel)
    }

    pub(crate) fn select(limits: &wgpu::Limits, downlevel: wgpu::DownlevelFlags) -> Self {
        let storage = limits.max_storage_buffers_per_shader_stage >= TABLE_COUNT as u32
            && downlevel.contains(wgpu::DownlevelFlags::VERTEX_STORAGE);
        Self {
            storage,
            trig_fill: storage && trig_fill_fits(limits, downlevel),
        }
    }

    pub(crate) fn binding_type(self) -> wgpu::BufferBindingType {
        if self.storage {
            wgpu::BufferBindingType::Storage { read_only: true }
        } else {
            wgpu::BufferBindingType::Uniform
        }
    }

    pub(crate) fn usage(self) -> wgpu::BufferUsages {
        if self.storage {
            wgpu::BufferUsages::STORAGE
        } else {
            wgpu::BufferUsages::UNIFORM
        }
    }

    /// The most records one arena chunk holds; unbounded with storage.
    pub(super) fn arena_records(self) -> usize {
        if self.storage {
            usize::MAX
        } else {
            RECORD_CHUNK
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn trig_fill_fits(limits: &wgpu::Limits, downlevel: wgpu::DownlevelFlags) -> bool {
    downlevel.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS) && crate::arc_trig_fill::fits(limits)
}

#[cfg(target_arch = "wasm32")]
fn trig_fill_fits(_limits: &wgpu::Limits, _downlevel: wgpu::DownlevelFlags) -> bool {
    false
}
