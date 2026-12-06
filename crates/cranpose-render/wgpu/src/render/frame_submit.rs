use std::sync::Arc;

#[cfg(target_arch = "wasm32")]
use crate::frame_graph::WgpuFrameEncoder;
use crate::{
    frame_graph::{FrameGraphError, FrameGraphExecution, WgpuFrameGraph, WgpuFrameGraphExecutor},
    gpu_target::GpuRendererInit,
};

// Balances `push_submit_validation_scopes` on unwind when a submission aborts
// before `pop_into` binds its scopes to a reusable validation pool slot.
#[cfg(target_arch = "wasm32")]
pub(crate) struct SubmitScopeGuard<'a> {
    device: &'a wgpu::Device,
    active: bool,
}

#[cfg(target_arch = "wasm32")]
impl<'a> SubmitScopeGuard<'a> {
    pub(crate) fn push(device: &'a wgpu::Device) -> Self {
        device.push_submit_validation_scopes();
        Self {
            device,
            active: true,
        }
    }

    pub(crate) fn pop_into(mut self, slot_id: usize) -> bool {
        self.active = false;
        self.device.pop_submit_validation_scopes(slot_id)
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for SubmitScopeGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.device.abort_submit_validation_scopes();
        }
    }
}

// The executor that records and submits a renderer's frame graphs, with the
// device and the queue it uses. Its owner keeps it beside the renderer, not in
// it, because a frame's passes borrow the renderer while the executor runs.
pub(crate) struct FrameSubmit {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    #[cfg(target_arch = "wasm32")]
    async_validation: bool,
    pub(crate) executor: WgpuFrameGraphExecutor,
}

impl FrameSubmit {
    pub(crate) fn new(init: &GpuRendererInit) -> Self {
        let mut executor = WgpuFrameGraphExecutor::new();
        executor.init_pass_timing(&init.target.device, &init.target.queue);
        #[cfg(target_arch = "wasm32")]
        let browser_webgpu = init.target.adapter_backend == wgpu::Backend::BrowserWebGpu;
        #[cfg(target_arch = "wasm32")]
        executor.batch_queue_writes(browser_webgpu);
        Self {
            device: Arc::clone(&init.target.device),
            queue: Arc::clone(&init.target.queue),
            #[cfg(target_arch = "wasm32")]
            async_validation: browser_webgpu,
            executor,
        }
    }

    #[inline]
    pub(crate) fn execute(
        &mut self,
        graph: WgpuFrameGraph<'_>,
    ) -> Result<FrameGraphExecution, FrameGraphError> {
        self.executor
            .execute_recorded_graph(&self.device, &self.queue, graph)
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn validates_asynchronously(&self) -> bool {
        self.async_validation
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin(&mut self, label: Option<&'static str>) -> WgpuFrameEncoder<'_> {
        self.executor.begin(&self.device, &self.queue, label)
    }

    pub(crate) fn end_pass_timing_frame(&self) {
        self.executor
            .end_pass_timing_frame(&self.device, &self.queue);
    }
}
