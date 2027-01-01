//! A renderer that draws its frames on a present thread.

use std::sync::Arc;

use crate::{
    GpuTarget, PresentObserver, WgpuRenderer, WgpuRendererError,
    gpu_target::StartupWorkers,
    pipeline_compiler::PipelineCompilation,
    present_backend::PresentBackend,
    present_handle::PresentHandle,
    present_runtime::{BoxedPresentObserver, PresentClock, PresentRuntimeInit},
    render::SharedImageTextures,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the start of a present thread in its own file"
)]
impl WgpuRenderer {
    /// [`init_gpu`][Self::init_gpu] for a renderer that draws on a present
    /// thread, which this call starts and which builds the GPU side itself.
    /// Frames then go through [`publish_frame`][Self::publish_frame] and
    /// [`drain_present_returns`][Self::drain_present_returns] in place of
    /// [`render`][Self::render].
    ///
    /// * `waker` wakes the caller's event loop each time the thread hands a
    ///   frame back.
    /// * `clock` is the caller's monotonic clock in nanoseconds, in which the
    ///   [`PresentTimings`](crate::PresentTimings) are; `None` leaves them at
    ///   zero.
    /// * `observer` runs on the present thread around every present to the
    ///   surface.
    pub fn init_gpu_threaded(
        &mut self,
        target: GpuTarget,
        waker: Arc<dyn Fn() + Send + Sync>,
        clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
        observer: Option<Box<dyn PresentObserver>>,
    ) -> Result<(), WgpuRendererError> {
        self.start_present_thread(
            move || Some((target, observer)),
            StartupWorkers::AfterPlaceholder,
            (waker, clock),
        )
    }

    /// [`init_gpu_threaded`][Self::init_gpu_threaded] ahead of the device and
    /// the window, so that the caller composes the first frame while they
    /// open. The present thread runs `open` for the target and the observer,
    /// and compiles what the first frame draws with before it has a surface.
    /// Where `open` returns `None` the thread ends, and the caller starts
    /// another one once there is a device.
    pub fn init_gpu_threaded_ahead(
        &mut self,
        open: impl FnOnce() -> Option<(GpuTarget, Option<Box<dyn PresentObserver>>)> + Send + 'static,
        waker: Arc<dyn Fn() + Send + Sync>,
        clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    ) -> Result<(), WgpuRendererError> {
        self.start_present_thread(open, StartupWorkers::StartNow, (waker, clock))
    }

    fn start_present_thread(
        &mut self,
        open: impl FnOnce() -> Option<(GpuTarget, Option<BoxedPresentObserver>)> + Send + 'static,
        startup_workers: StartupWorkers,
        host: (Arc<dyn Fn() + Send + Sync>, Option<PresentClock>),
    ) -> Result<(), WgpuRendererError> {
        self.retire_live_backend();
        self.renderer_epoch = self.renderer_epoch.wrapping_add(1);
        self.frontend
            .reset_retained(PipelineCompilation::Background);
        let handle =
            self.spawn_present_thread(open, self.renderer_epoch, None, startup_workers, host)?;
        self.backend = PresentBackend::Threaded(handle);
        Ok(())
    }

    // A present thread with a renderer of `renderer_epoch` on the target that
    // `open` returns.
    pub(crate) fn spawn_present_thread(
        &self,
        open: impl FnOnce() -> Option<(GpuTarget, Option<BoxedPresentObserver>)> + Send + 'static,
        renderer_epoch: u64,
        shared_images: Option<SharedImageTextures>,
        startup_workers: StartupWorkers,
        (waker, clock): (Arc<dyn Fn() + Send + Sync>, Option<PresentClock>),
    ) -> Result<PresentHandle, WgpuRendererError> {
        let gpu_init = self.gpu_init_on(renderer_epoch, PipelineCompilation::Background);
        let memory_budget = self.frontend.memory_budget;
        let init = move || {
            let (target, observer) = open()?;
            let mut gpu = gpu_init(target);
            gpu.startup_workers = startup_workers;
            gpu.shared_images = shared_images;
            Some(PresentRuntimeInit {
                gpu,
                memory_budget,
                clock,
                observer,
            })
        };
        PresentHandle::spawn(init, waker).map_err(WgpuRendererError::Wgpu)
    }

    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn init_gpu_inline_for_tests(&mut self, target: GpuTarget) -> crate::InlinePresentRuntime {
        let mut gpu = self.next_gpu_init(target, PipelineCompilation::Background);
        gpu.startup_workers = StartupWorkers::Defer;
        let init = PresentRuntimeInit {
            gpu,
            memory_budget: self.frontend.memory_budget,
            clock: None,
            observer: None,
        };
        let (handle, state, msg_rx) = PresentHandle::new_inline(init, Arc::new(|| {}));
        self.backend = PresentBackend::Threaded(handle);
        crate::InlinePresentRuntime::new(state, msg_rx)
    }
}
