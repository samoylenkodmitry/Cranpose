use std::sync::{Arc, OnceLock};

use web_time::Instant;

use crate::{
    pipeline_compiler::{CompileLane, CompilerSend, CompilerSync, DemandSlot, PipelineCompiler},
    pipeline_recorder::PipelineRecorder,
};

/// A GPU resource created once, by whichever thread asks first: a job
/// queued on the background compiler, or the frame that needs it. A frame
/// arriving while that job is under way waits for that one creation rather
/// than starting a second.
pub(crate) struct LazyGpuResource<T> {
    label: &'static str,
    value: Arc<OnceLock<T>>,
    demand: DemandSlot,
}

impl<T> Clone for LazyGpuResource<T> {
    fn clone(&self) -> Self {
        Self {
            label: self.label,
            value: Arc::clone(&self.value),
            demand: self.demand.clone(),
        }
    }
}

impl<T> LazyGpuResource<T> {
    pub(crate) fn new(label: &'static str) -> Self {
        Self {
            label,
            value: Arc::new(OnceLock::new()),
            demand: DemandSlot::default(),
        }
    }

    pub(crate) fn touch_demand(&self, compiler: &PipelineCompiler) {
        self.demand.touch(compiler.current_frame());
    }

    pub(crate) fn try_queue_demand(&self) -> bool {
        self.demand.try_queue()
    }

    pub(crate) fn is_demand_queued(&self) -> bool {
        self.demand.is_queued()
    }

    pub(crate) fn get_or_init(&self, backend: wgpu::Backend, create: impl FnOnce() -> T) -> &T {
        self.value.get_or_init(|| {
            let started = Instant::now();
            let value = create();
            log::debug!(
                "[gpu-pipeline] {:?} {} ready in {:.1} ms",
                backend,
                self.label,
                crate::render::instant_ms(started, Instant::now()),
            );
            value
        })
    }

    pub(crate) fn get(&self) -> Option<&T> {
        self.value.get()
    }

    /// The resource while it is still being built, for whoever waits for it
    /// to land.
    pub(crate) fn pending(&self) -> Pending<T> {
        Pending {
            value: Arc::clone(&self.value),
            demand: self.demand.clone(),
        }
    }

    pub(crate) fn for_draw(
        &self,
        recorder: &PipelineRecorder,
        backend: wgpu::Backend,
        create: impl FnOnce() -> T,
    ) -> &T {
        if let Some(value) = self.get() {
            return value;
        }
        recorder.during_demand(|| self.get_or_init(backend, create))
    }

    pub(crate) fn label(&self) -> &'static str {
        self.label
    }
}

/// A resource a compiler thread or a later frame builds, which a caller
/// waits for without blocking on it.
pub(crate) struct Pending<T> {
    pub(crate) value: Arc<OnceLock<T>>,
    pub(crate) demand: DemandSlot,
}

impl<T> Pending<T> {
    pub(crate) fn untracked(value: Arc<OnceLock<T>>) -> Self {
        Self {
            value,
            demand: DemandSlot::default(),
        }
    }

    /// Whether the resource is built.
    pub(crate) fn landed(&self) -> bool {
        self.value.get().is_some()
    }
}

impl<T: CompilerSend + CompilerSync + 'static> LazyGpuResource<T> {
    /// Queues the creation on `lane` of the background compiler.
    pub(crate) fn queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        create: impl FnOnce() -> T + CompilerSend + 'static,
    ) {
        let resource = self.clone();
        if lane == CompileLane::Demanded {
            self.touch_demand(compiler);
            compiler.enqueue_demanded(self.demand.clone(), move || {
                resource.get_or_init(backend, create);
            });
        } else {
            compiler.enqueue(lane, move || {
                resource.get_or_init(backend, create);
            });
        }
    }
}

#[cfg(test)]
#[path = "tests/lazy_resource_tests.rs"]
mod tests;
