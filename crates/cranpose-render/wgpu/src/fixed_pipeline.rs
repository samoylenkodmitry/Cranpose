//! Render pipelines the renderer builds from its own fixed sources: blurs,
//! blits, images and glyphs. A launch records, by label, the ones it draws
//! with, and later launches queue those on the warm-up lane before their
//! frames ask for them.

use std::cell::Cell;

use crate::{
    lazy_resource::{LazyGpuResource, Pending},
    pipeline_compiler::{CompileLane, CompilerSend, PipelineCompiler, QueueState},
    pipeline_recorder::PipelineRecorder,
};

/// One fixed render pipeline, named by a label no other fixed pipeline
/// shares.
pub(crate) struct FixedPipeline {
    resource: LazyGpuResource<wgpu::RenderPipeline>,
    // Compiler epoch in which this build was last queued (`0` = never queued).
    queued_epoch: Cell<u64>,
    // Compiler epoch in which this build was last queued on a demand or
    // stand-in lane, so a warm-up still promotes ahead of heavy shaders.
    demanded_epoch: Cell<u64>,
    drawn: Cell<bool>,
}

fn demands_priority(lane: CompileLane) -> bool {
    matches!(lane, CompileLane::StandIn | CompileLane::Demanded)
}

impl FixedPipeline {
    pub(crate) fn new(label: &'static str) -> Self {
        Self::from_resource(LazyGpuResource::new(label))
    }

    pub(crate) fn from_resource(resource: LazyGpuResource<wgpu::RenderPipeline>) -> Self {
        Self {
            resource,
            queued_epoch: Cell::new(0),
            demanded_epoch: Cell::new(0),
            drawn: Cell::new(false),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn shared(
        shared: &crate::shared_device_pipelines::SharedDevicePipelines,
        format: wgpu::TextureFormat,
        label: &'static str,
    ) -> Self {
        Self::from_resource(shared.fixed_pipeline(format, label))
    }

    /// The pipeline for a draw, built here if nothing has built it yet. The
    /// first draw is noted with `recorder`.
    pub(crate) fn for_draw(
        &self,
        recorder: &PipelineRecorder,
        backend: wgpu::Backend,
        create: impl FnOnce() -> wgpu::RenderPipeline,
    ) -> &wgpu::RenderPipeline {
        self.note_drawn(recorder);
        self.resource.for_draw(recorder, backend, create)
    }

    /// The pipeline for a draw, or `None` while it compiles: a missing one
    /// is queued on the demand lane, and the draw is left out until it
    /// lands. It is built here when the loaded driver cache holds it or
    /// nothing else can build it. The first draw is noted with `recorder`.
    pub(crate) fn when_ready<J>(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> Option<&wgpu::RenderPipeline>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        self.when_ready_on_lane(recorder, compiler, CompileLane::Demanded, backend, job)
    }

    #[inline]
    pub(crate) fn when_ready_on_lane<J>(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> Option<&wgpu::RenderPipeline>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        self.note_drawn(recorder);
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            if self.resource.get().is_none() {
                self.queue(compiler, lane, backend, job());
            }
            return None;
        }
        if let Some(pipeline) = self.resource.get() {
            return pipeline.await_ready().then_some(pipeline);
        }
        self.build_missing(recorder, compiler, lane, backend, job)
    }

    // Out of line: a pipeline is missing for its first draws only.
    #[inline(never)]
    fn build_missing<J>(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> Option<&wgpu::RenderPipeline>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        if compiler.queue_state(self.queued_epoch.get()) == QueueState::BuildInline {
            let pipeline = self.resource.for_draw(recorder, backend, || job()());
            return pipeline.await_ready().then_some(pipeline);
        }
        self.queue(compiler, lane, backend, job());
        None
    }

    /// The pipeline when it is built and ready to draw without stalling.
    pub(crate) fn built(&self) -> Option<&wgpu::RenderPipeline> {
        self.resource.get().filter(|pipeline| pipeline.is_ready())
    }

    // Starts an async stand-in pipeline without marking it left out: speculative
    // warm-ups must not schedule a redraw on a complete frame, and a missed draw
    // already awaits its own target pipeline in that frame's batch.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn queue_or_start_background(
        &self,
        compiler: &PipelineCompiler,
        (lane, backend): (CompileLane, wgpu::Backend),
        create: FixedPipelineJob,
    ) {
        if self.resource.get().is_none() {
            if compiler.queue_state(self.queued_epoch.get()) == QueueState::BuildInline {
                let _ = self.resource.get_or_init(backend, create);
            } else {
                self.queue(compiler, lane, backend, create);
            }
        }
    }

    // Notes with `recorder` the first draw that takes this pipeline, or
    // another in its place, for the next launches to build it ahead.
    #[inline]
    pub(crate) fn note_drawn(&self, recorder: &PipelineRecorder) {
        if !self.drawn.replace(true) {
            recorder.note_fixed(self.resource.label(), recorder.in_first_screen());
        }
    }

    // Whether drawing with this pipeline now will use the real pipeline without
    // queuing a deferred compile or waiting on async browser creation.
    pub(crate) fn slot_addr(&self) -> usize {
        self.resource.slot_addr()
    }

    pub(crate) fn built_if_unheld(
        &self,
        compiler: &PipelineCompiler,
    ) -> Option<&wgpu::RenderPipeline> {
        (!compiler.holds_pipeline(self.slot_addr()))
            .then(|| self.built())
            .flatten()
    }

    pub(crate) fn is_ready_now(&self, compiler: &PipelineCompiler, backend: wgpu::Backend) -> bool {
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            return false;
        }
        if let Some(pipeline) = self.resource.get() {
            return pipeline.is_ready();
        }
        compiler.queue_state(self.queued_epoch.get()) == QueueState::BuildInline
            && backend != wgpu::Backend::BrowserWebGpu
    }

    /// Queues the build on `lane` unless it is already built or queued at
    /// equal or higher priority.
    pub(crate) fn queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        create: impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    ) {
        if self.resource.get().is_none() {
            self.queue_missing(compiler, lane, backend, create);
        }
    }

    // Out of line, as `build_missing` is.
    #[inline(never)]
    fn queue_missing(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        create: impl FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    ) {
        let queued = self.queued_epoch.get();
        let should_queue = match compiler.warm_queue_state(queued) {
            QueueState::BuildInline => false,
            QueueState::Enqueue => true,
            QueueState::InFlight => demands_priority(lane) && self.demanded_epoch.get() != queued,
        };
        if should_queue {
            let assigned = self.resource.queue(compiler, lane, backend, create);
            self.queued_epoch.set(assigned);
            if demands_priority(lane) {
                self.demanded_epoch.set(assigned);
            }
        }
    }

    // Builds the pipeline, which `job` makes, on `lane` ahead of its first
    // draw unless it is built or the compiler builds nothing ahead.
    pub(crate) fn prefetch<J>(
        &self,
        lane: CompileLane,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> Option<Pending<wgpu::RenderPipeline>>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        if !compiler.builds_ahead() || self.resource.get().is_some() {
            return None;
        }
        self.prefetch_missing(lane, compiler, backend, job)
    }

    // Out of line, as `build_missing` is.
    #[inline(never)]
    fn prefetch_missing<J>(
        &self,
        lane: CompileLane,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> Option<Pending<wgpu::RenderPipeline>>
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        let queued = self.queued_epoch.get();
        let state = compiler.warm_queue_state(queued);
        let needs_queue = match state {
            QueueState::BuildInline => return None,
            QueueState::Enqueue => true,
            QueueState::InFlight => demands_priority(lane) && self.demanded_epoch.get() != queued,
        };
        if needs_queue {
            self.queue(compiler, lane, backend, job());
        }
        Some(self.resource.pending_at(self.queued_epoch.get()))
    }

    /// Whether the pipeline is built; when it is not, its build, which
    /// `job` makes, is queued on the demand lane.
    pub(crate) fn ready_or_queue<J>(
        &self,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> bool
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        self.ready_or_queue_on_lane(compiler, CompileLane::Demanded, backend, job)
    }

    // Whether the pipeline is built; when it is not, its build queues on `lane`.
    pub(crate) fn ready_or_queue_on_lane<J>(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: impl FnOnce() -> J,
    ) -> bool
    where
        J: FnOnce() -> wgpu::RenderPipeline + CompilerSend + 'static,
    {
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            if self.resource.get().is_none() {
                self.queue(compiler, lane, backend, job());
            }
            return false;
        }
        if let Some(pipeline) = self.resource.get() {
            return pipeline.await_ready();
        }
        if compiler.queue_state(self.queued_epoch.get()) != QueueState::BuildInline {
            self.queue(compiler, lane, backend, job());
            return false;
        }
        #[cfg(target_arch = "wasm32")]
        if backend == wgpu::Backend::BrowserWebGpu {
            return self.resource.get_or_init(backend, || job()()).await_ready();
        }
        true
    }

    pub(crate) fn is_queued_or_built(&self) -> bool {
        self.resource.get().is_some() || self.queued_epoch.get() != 0
    }

    pub(crate) fn label(&self) -> &'static str {
        self.resource.label()
    }

    pub(crate) fn pending(&self) -> Pending<wgpu::RenderPipeline> {
        self.resource.pending_at(self.queued_epoch.get())
    }

    /// Builds the pipeline here unless it is built, ahead of its first draw,
    /// which is still the one noted as drawn.
    pub(crate) fn build_ahead(
        &self,
        recorder: &PipelineRecorder,
        backend: wgpu::Backend,
        create: impl FnOnce() -> wgpu::RenderPipeline,
    ) -> &wgpu::RenderPipeline {
        self.resource.for_draw(recorder, backend, create)
    }
}

/// The creation of one fixed pipeline, owning clones of everything it reads
/// so the background compiler can run it as well as the frame.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type FixedPipelineJob = Box<dyn FnOnce() -> wgpu::RenderPipeline + Send + 'static>;
#[cfg(target_arch = "wasm32")]
pub(crate) type FixedPipelineJob = Box<dyn FnOnce() -> wgpu::RenderPipeline + 'static>;
pub(crate) type FixedPipelineJobFactory<'a> = &'a dyn Fn() -> FixedPipelineJob;
