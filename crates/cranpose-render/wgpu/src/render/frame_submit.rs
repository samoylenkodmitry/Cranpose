use std::{fmt, sync::Arc};
#[cfg(target_arch = "wasm32")]
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

#[cfg(target_arch = "wasm32")]
use crate::frame_graph::WgpuFrameEncoder;
use crate::{
    device_error_sentry::{DeviceErrorSentry, SubmitDeviceFailure},
    frame_graph::{FrameGraphError, FrameGraphExecution, WgpuFrameGraph, WgpuFrameGraphExecutor},
    gpu_target::GpuRendererInit,
};

#[derive(Debug)]
pub(crate) enum FrameSubmitError {
    Graph(FrameGraphError),
    DeviceError,
    DeviceLost,
}

impl From<SubmitDeviceFailure> for FrameSubmitError {
    fn from(failure: SubmitDeviceFailure) -> Self {
        match failure {
            SubmitDeviceFailure::Error => Self::DeviceError,
            SubmitDeviceFailure::Lost => Self::DeviceLost,
        }
    }
}

impl fmt::Display for FrameSubmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Graph(error) => fmt::Display::fmt(error, f),
            Self::DeviceError => {
                f.write_str("GPU device reported an error during frame submission")
            }
            Self::DeviceLost => f.write_str("GPU device was lost during frame submission"),
        }
    }
}

#[cfg(target_arch = "wasm32")]
type ErrorScopeFuture = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
pub(crate) struct ErrorMark {
    total: u64,
    uncaptured: u64,
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct AsyncErrorScopes {
    // Declared in reverse push order so implicit Drop pops in strict LIFO order.
    internal: wgpu::ErrorScopeGuard,
    oom: wgpu::ErrorScopeGuard,
    validation: wgpu::ErrorScopeGuard,
}

#[cfg(target_arch = "wasm32")]
impl AsyncErrorScopes {
    pub(crate) fn push(device: &wgpu::Device) -> Self {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        Self {
            internal,
            oom,
            validation,
        }
    }

    pub(crate) fn pop(self) -> [Option<ErrorScopeFuture>; 3] {
        // Error scopes must be popped in reverse push order.
        let internal = Box::pin(self.internal.pop()) as ErrorScopeFuture;
        let oom = Box::pin(self.oom.pop()) as ErrorScopeFuture;
        let validation = Box::pin(self.validation.pop()) as ErrorScopeFuture;
        [Some(internal), Some(oom), Some(validation)]
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct AsyncSubmitCheck {
    scopes: [Option<ErrorScopeFuture>; 3],
    uncaptured_before: u64,
    failed: bool,
}

#[cfg(target_arch = "wasm32")]
impl AsyncSubmitCheck {
    fn new(scopes: [Option<ErrorScopeFuture>; 3], uncaptured_before: u64) -> Self {
        Self {
            scopes,
            uncaptured_before,
            failed: false,
        }
    }

    pub(crate) fn poll(&mut self, device_errors: &DeviceErrorSentry) -> Poll<bool> {
        if device_errors.lost() {
            self.failed = true;
            self.scopes = [None, None, None];
            return Poll::Ready(false);
        }
        let mut cx = Context::from_waker(Waker::noop());
        let mut all_ready = true;
        for slot in &mut self.scopes {
            if let Some(future) = slot.as_mut() {
                match future.as_mut().poll(&mut cx) {
                    Poll::Ready(error) => {
                        if let Some(error) = error {
                            device_errors.record_captured(&error);
                            self.failed = true;
                        }
                        *slot = None;
                    }
                    Poll::Pending => {
                        all_ready = false;
                    }
                }
            }
        }
        if !all_ready {
            return Poll::Pending;
        }
        let ok = !self.failed
            && !device_errors.lost()
            && device_errors.uncaptured_error_count() == self.uncaptured_before;
        Poll::Ready(ok)
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) enum WasmSubmitOutcome {
    Confirmed(FrameGraphExecution),
    Pending(FrameGraphExecution, AsyncSubmitCheck),
}

// The executor that records and submits a renderer's frame graphs, with the
// device and the queue it uses. Its owner keeps it beside the renderer, not in
// it, because a frame's passes borrow the renderer while the executor runs.
pub(crate) struct FrameSubmit {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    device_errors: Arc<DeviceErrorSentry>,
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
            device_errors: Arc::clone(&init.device_errors),
            #[cfg(target_arch = "wasm32")]
            async_validation: browser_webgpu,
            executor,
        }
    }

    pub(crate) fn execute(
        &mut self,
        graph: WgpuFrameGraph<'_>,
    ) -> Result<FrameGraphExecution, FrameSubmitError> {
        let errors_before = self.device_errors.error_count();
        let execution = self
            .executor
            .execute_recorded_graph(&self.device, &self.queue, graph)
            .map_err(FrameSubmitError::Graph)?;
        if let Some(failure) = self.device_errors.submit_failure_since(errors_before) {
            return Err(failure.into());
        }
        Ok(execution)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn validates_asynchronously(&self) -> bool {
        self.async_validation
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn error_mark(&self) -> ErrorMark {
        ErrorMark {
            total: self.device_errors.error_count(),
            uncaptured: self.device_errors.uncaptured_error_count(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn begin(&mut self, label: Option<&'static str>) -> WgpuFrameEncoder<'_> {
        self.executor.begin(&self.device, &self.queue, label)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn verify_wasm_submit(
        &self,
        execution: FrameGraphExecution,
        popped_scopes: Option<[Option<ErrorScopeFuture>; 3]>,
        errors_before: ErrorMark,
    ) -> Result<WasmSubmitOutcome, FrameSubmitError> {
        if let Some(failure) = self.device_errors.submit_failure_since(errors_before.total) {
            return Err(failure.into());
        }
        let Some(scopes) = popped_scopes else {
            return Ok(WasmSubmitOutcome::Confirmed(execution));
        };
        let mut check = AsyncSubmitCheck::new(scopes, errors_before.uncaptured);
        match check.poll(&self.device_errors) {
            Poll::Ready(true) => Ok(WasmSubmitOutcome::Confirmed(execution)),
            Poll::Ready(false) => Err(if self.device_errors.lost() {
                FrameSubmitError::DeviceLost
            } else {
                FrameSubmitError::DeviceError
            }),
            Poll::Pending => Ok(WasmSubmitOutcome::Pending(execution, check)),
        }
    }

    pub(crate) fn end_pass_timing_frame(&self) {
        self.executor
            .end_pass_timing_frame(&self.device, &self.queue);
    }
}
