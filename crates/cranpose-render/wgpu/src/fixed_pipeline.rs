//! Render pipelines the renderer builds from its own fixed sources: blurs,
//! blits, images and glyphs. A launch records, by label, the ones it draws
//! with, and later launches queue those on the warm-up lane before their
//! frames ask for them.

use std::cell::Cell;

use crate::{
    lazy_resource::{LazyGpuResource, Pending, QueuedBuild},
    pipeline_compiler::{CompileLane, PipelineCompiler, QueueState},
    pipeline_recorder::PipelineRecorder,
};

/// One fixed render pipeline, named by a label no other fixed pipeline
/// shares.
pub(crate) struct FixedPipeline {
    resource: LazyGpuResource<wgpu::RenderPipeline>,
    build: QueuedBuild,
    drawn: Cell<bool>,
}

impl FixedPipeline {
    pub(crate) fn new(label: &'static str) -> Self {
        Self::from_resource(LazyGpuResource::new(label))
    }

    pub(crate) fn from_resource(resource: LazyGpuResource<wgpu::RenderPipeline>) -> Self {
        Self {
            resource,
            build: QueuedBuild::default(),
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
    #[inline]
    pub(crate) fn for_draw(
        &self,
        recorder: &PipelineRecorder,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> &wgpu::RenderPipeline {
        self.note_drawn(recorder);
        match self.resource.get() {
            Some(pipeline) => pipeline,
            None => self.build_ahead(recorder, backend, &job),
        }
    }

    /// The pipeline for a draw, or `None` while it compiles: a missing one
    /// is queued on the demand lane, and the draw is left out until it
    /// lands. It is built here when the loaded driver cache holds it or
    /// nothing else can build it. The first draw is noted with `recorder`.
    #[inline]
    pub(crate) fn when_ready(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<&wgpu::RenderPipeline> {
        self.when_ready_on_lane(recorder, compiler, CompileLane::Demanded, backend, job)
    }

    #[inline]
    pub(crate) fn when_ready_on_lane(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<&wgpu::RenderPipeline> {
        self.note_drawn(recorder);
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            self.queue(compiler, lane, backend, &job);
            return None;
        }
        if let Some(pipeline) = self.resource.get() {
            return pipeline.await_ready().then_some(pipeline);
        }
        self.build_missing(recorder, compiler, lane, backend, &job)
    }

    // Out of line and one for every kind of pipeline: a pipeline is missing
    // for its first draws only.
    #[inline(never)]
    fn build_missing(
        &self,
        recorder: &PipelineRecorder,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: FixedPipelineJobFactory<'_>,
    ) -> Option<&wgpu::RenderPipeline> {
        if compiler.queue_state(self.build.epoch()) == QueueState::BuildInline {
            let pipeline = self.build_ahead(recorder, backend, job);
            return pipeline.await_ready().then_some(pipeline);
        }
        self.queue(compiler, lane, backend, job);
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
        job: FixedPipelineJobFactory<'_>,
    ) {
        if compiler.queue_state(self.build.epoch()) == QueueState::BuildInline {
            let _ = self.resource.get_or_init(backend, || job()());
        } else {
            self.queue(compiler, lane, backend, job);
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

    // Whether drawing with this pipeline now will use the real pipeline without
    // queuing a deferred compile or waiting on async browser creation.
    pub(crate) fn is_ready_now(&self, compiler: &PipelineCompiler, backend: wgpu::Backend) -> bool {
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            return false;
        }
        if let Some(pipeline) = self.resource.get() {
            return pipeline.is_ready();
        }
        compiler.queue_state(self.build.epoch()) == QueueState::BuildInline
            && backend != wgpu::Backend::BrowserWebGpu
    }

    /// Queues the build, which `job` makes, on `lane` unless it is already
    /// built or queued at equal or higher priority.
    pub(crate) fn queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: FixedPipelineJobFactory<'_>,
    ) {
        if self.resource.get().is_none() && self.build.wants(compiler, lane) {
            self.build
                .queue(&self.resource, compiler, (lane, backend), job());
        }
    }

    // Builds the pipeline, which `job` makes, on `lane` ahead of its first
    // draw unless it is built or the compiler builds nothing ahead.
    #[inline]
    pub(crate) fn prefetch(
        &self,
        lane: CompileLane,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> Option<Pending<wgpu::RenderPipeline>> {
        if !compiler.builds_ahead() || self.resource.get().is_some() {
            return None;
        }
        self.prefetch_missing(lane, compiler, backend, &job)
    }

    // Out of line, as `build_missing` is.
    #[inline(never)]
    fn prefetch_missing(
        &self,
        lane: CompileLane,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: FixedPipelineJobFactory<'_>,
    ) -> Option<Pending<wgpu::RenderPipeline>> {
        if compiler.warm_queue_state(self.build.epoch()) == QueueState::BuildInline {
            return None;
        }
        self.queue(compiler, lane, backend, job);
        Some(self.pending())
    }

    /// Whether the pipeline is built; when it is not, its build, which
    /// `job` makes, is queued on the demand lane.
    #[inline]
    pub(crate) fn ready_or_queue(
        &self,
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> bool {
        self.ready_or_queue_on_lane(compiler, CompileLane::Demanded, backend, job)
    }

    // Whether the pipeline is built; when it is not, its build queues on `lane`.
    #[inline]
    pub(crate) fn ready_or_queue_on_lane(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: impl Fn() -> FixedPipelineJob,
    ) -> bool {
        if compiler.holds_pipeline(self.resource.slot_addr()) {
            self.queue(compiler, lane, backend, &job);
            return false;
        }
        match self.resource.get() {
            Some(pipeline) => pipeline.await_ready(),
            None => self.missing_or_queue(compiler, lane, backend, &job),
        }
    }

    // Out of line, as `build_missing` is. Whether the draw that asks may
    // build the missing pipeline itself.
    #[inline(never)]
    fn missing_or_queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        job: FixedPipelineJobFactory<'_>,
    ) -> bool {
        if compiler.queue_state(self.build.epoch()) != QueueState::BuildInline {
            self.queue(compiler, lane, backend, job);
            return false;
        }
        #[cfg(target_arch = "wasm32")]
        if backend == wgpu::Backend::BrowserWebGpu {
            return self.resource.get_or_init(backend, || job()()).await_ready();
        }
        true
    }

    pub(crate) fn is_queued_or_built(&self) -> bool {
        self.resource.get().is_some() || self.build.epoch() != 0
    }

    pub(crate) fn label(&self) -> &'static str {
        self.resource.label()
    }

    pub(crate) fn pending(&self) -> Pending<wgpu::RenderPipeline> {
        self.resource.pending_at(self.build.epoch())
    }

    /// Builds the pipeline here unless it is built, ahead of its first draw,
    /// which is still the one noted as drawn.
    #[inline(never)]
    pub(crate) fn build_ahead(
        &self,
        recorder: &PipelineRecorder,
        backend: wgpu::Backend,
        job: FixedPipelineJobFactory<'_>,
    ) -> &wgpu::RenderPipeline {
        self.resource.for_draw(recorder, backend, || job()())
    }
}

/// The creation of one fixed pipeline, owning clones of everything it reads
/// so the background compiler can run it as well as the frame.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type FixedPipelineJob = Box<dyn FnOnce() -> wgpu::RenderPipeline + Send + 'static>;
#[cfg(target_arch = "wasm32")]
pub(crate) type FixedPipelineJob = Box<dyn FnOnce() -> wgpu::RenderPipeline + 'static>;
pub(crate) type FixedPipelineJobFactory<'a> = &'a dyn Fn() -> FixedPipelineJob;
