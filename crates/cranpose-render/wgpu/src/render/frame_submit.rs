use std::sync::Arc;

#[cfg(target_arch = "wasm32")]
use crate::frame_graph::WgpuFrameEncoder;
#[cfg(not(target_arch = "wasm32"))]
use crate::frame_graph::{FrameGraphError, PassContext};
use crate::{
    frame_graph::{FrameGraphExecution, WgpuFrameGraphExecutor},
    gpu_target::GpuRendererInit,
};

// Balances `SubmitValidationPool::push_scopes` on unwind when a submission
// aborts before `pop_into` binds its scopes to a reusable validation slot.
#[cfg(target_arch = "wasm32")]
pub(crate) struct SubmitScopeGuard<'a> {
    pool: &'a wgpu::SubmitValidationPool,
    active: bool,
}

#[cfg(target_arch = "wasm32")]
impl<'a> SubmitScopeGuard<'a> {
    pub(crate) fn push(pool: &'a wgpu::SubmitValidationPool) -> Self {
        pool.push_scopes();
        Self { pool, active: true }
    }

    pub(crate) fn pop_into(mut self, slot_id: usize) -> bool {
        self.active = false;
        self.pool.pop_scopes(slot_id)
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for SubmitScopeGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.pool.abort_scopes();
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
    pub(crate) scratch: crate::draw_pass::EncodeScratch,
}

impl FrameSubmit {
    pub(crate) fn new(init: &GpuRendererInit) -> Self {
        let mut executor = WgpuFrameGraphExecutor::new();
        executor.init_pass_timing(&init.target.device, &init.target.queue);
        #[cfg(target_arch = "wasm32")]
        let browser_webgpu = init.target.adapter_backend == wgpu::Backend::BrowserWebGpu;
        #[cfg(target_arch = "wasm32")]
        executor
            .batch_queue_writes(browser_webgpu.then(|| wgpu::Device::clone(&init.target.device)));
        Self {
            device: Arc::clone(&init.target.device),
            queue: Arc::clone(&init.target.queue),
            #[cfg(target_arch = "wasm32")]
            async_validation: browser_webgpu,
            executor,
            scratch: crate::draw_pass::EncodeScratch::default(),
        }
    }

    #[inline]
    pub(crate) fn execute_commands(
        &mut self,
        label: Option<&'static str>,
        record: impl FnOnce(&mut wgpu::CommandEncoder),
    ) -> FrameGraphExecution {
        self.executor
            .execute_commands(&self.device, &self.queue, label, record)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn execute_single_recorded_pass(
        &mut self,
        label: Option<&'static str>,
        encode: impl for<'pass> FnOnce(
            &mut PassContext<'pass>,
            &mut crate::draw_pass::EncodeScratch,
        ) -> Result<(), String>,
    ) -> Result<FrameGraphExecution, FrameGraphError> {
        let scratch = &mut self.scratch;
        self.executor
            .execute_single_recorded_pass(&self.device, &self.queue, label, |pass| {
                encode(pass, scratch)
            })
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(crate) fn validates_asynchronously(&self) -> bool {
        self.async_validation
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin(
        &mut self,
        label: Option<&'static str>,
    ) -> (WgpuFrameEncoder<'_>, &mut crate::draw_pass::EncodeScratch) {
        (
            self.executor.begin(&self.device, &self.queue, label),
            &mut self.scratch,
        )
    }

    pub(crate) fn end_pass_timing_frame(&self) {
        self.executor
            .end_pass_timing_frame(&self.device, &self.queue);
    }
}
