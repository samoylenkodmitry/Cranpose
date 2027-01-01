use alloc::boxed::Box;

use smallvec::SmallVec;

use crate::{
    DeviceError, DynCommandBuffer, DynFence, DynResource, DynSurface, DynSurfaceTexture,
    FenceValue, Queue, SurfaceError,
};

use super::DynResourceExt as _;

pub trait DynQueue: DynResource {
    /// Dynamic version of [Queue::submit]
    unsafe fn submit(
        &self,
        command_buffers: &[&dyn DynCommandBuffer],
        surface_textures: &[&dyn DynSurfaceTexture],
        signal_fence: (&dyn DynFence, FenceValue),
    ) -> Result<(), DeviceError>;
    /// Dynamic version of [Queue::present]
    unsafe fn present(
        &self,
        surface: &dyn DynSurface,
        texture: Box<dyn DynSurfaceTexture>,
        damage_rects: &[wgt::Rect<u32>],
    ) -> Result<(), SurfaceError>;
    /// Dynamic version of [Queue::copy_presented]
    unsafe fn copy_presented(
        &self,
        surface: &dyn DynSurface,
        from: u64,
        to: &dyn DynSurfaceTexture,
    ) -> bool;
    /// Dynamic version of [Queue::get_timestamp_period]
    unsafe fn get_timestamp_period(&self) -> f32;
    /// Dynamic version of [Queue::wait_for_idle]
    unsafe fn wait_for_idle(&self) -> Result<(), DeviceError>;
    /// Dynamic version of [Queue::write_buffer]
    #[cfg(any(webgl, Emscripten))]
    unsafe fn write_buffer(
        &self,
        buffer: &dyn crate::DynBuffer,
        offset: wgt::BufferAddress,
        data: &[u8],
    );
}

impl<Q: Queue + DynResource> DynQueue for Q {
    unsafe fn submit(
        &self,
        command_buffers: &[&dyn DynCommandBuffer],
        surface_textures: &[&dyn DynSurfaceTexture],
        signal_fence: (&dyn DynFence, FenceValue),
    ) -> Result<(), DeviceError> {
        let command_buffers = command_buffers
            .iter()
            .map(|cb| (*cb).expect_downcast_ref())
            .collect::<SmallVec<[_; 8]>>();
        let surface_textures = surface_textures
            .iter()
            .map(|surface| (*surface).expect_downcast_ref())
            .collect::<SmallVec<[_; 2]>>();
        let signal_fence = (signal_fence.0.expect_downcast_ref(), signal_fence.1);
        unsafe { Q::submit(self, &command_buffers, &surface_textures, signal_fence) }
    }

    unsafe fn present(
        &self,
        surface: &dyn DynSurface,
        texture: Box<dyn DynSurfaceTexture>,
        damage_rects: &[wgt::Rect<u32>],
    ) -> Result<(), SurfaceError> {
        let surface = surface.expect_downcast_ref();
        unsafe { Q::present(self, surface, texture.unbox(), damage_rects) }
    }

    unsafe fn copy_presented(
        &self,
        surface: &dyn DynSurface,
        from: u64,
        to: &dyn DynSurfaceTexture,
    ) -> bool {
        let surface = surface.expect_downcast_ref();
        unsafe { Q::copy_presented(self, surface, from, to.expect_downcast_ref()) }
    }

    unsafe fn get_timestamp_period(&self) -> f32 {
        unsafe { Q::get_timestamp_period(self) }
    }

    unsafe fn wait_for_idle(&self) -> Result<(), DeviceError> {
        unsafe { Q::wait_for_idle(self) }
    }

    #[cfg(any(webgl, Emscripten))]
    unsafe fn write_buffer(
        &self,
        buffer: &dyn crate::DynBuffer,
        offset: wgt::BufferAddress,
        data: &[u8],
    ) {
        unsafe { Q::write_buffer(self, buffer.expect_downcast_ref(), offset, data) }
    }
}
