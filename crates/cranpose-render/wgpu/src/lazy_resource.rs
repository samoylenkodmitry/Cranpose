use std::sync::{Arc, OnceLock};

use web_time::Instant;

use crate::{
    pipeline_compiler::{
        CompileLane, CompilerSend, CompilerSync, DemandSlot, PipelineCompiler, QueuedDemand,
        QueuedWarmUp,
    },
    pipeline_recorder::PipelineRecorder,
};

// A GPU resource created once, by whichever thread asks first: a job queued on
// the background compiler, or the frame that needs it. A frame arriving while
// that job is under way waits for that one creation rather than starting a
// second.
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

    pub(crate) fn try_queue_demand(&self) -> Option<QueuedDemand> {
        self.demand.try_queue_demand()
    }

    pub(crate) fn try_queue_warm_up(&self) -> Option<QueuedWarmUp> {
        self.demand.try_queue_warm_up()
    }

    pub(crate) fn is_demand_queued(&self) -> bool {
        self.demand.is_queued()
    }

    pub(crate) fn is_warmed(&self) -> bool {
        self.demand.is_warmed()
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

    // The resource while it is still being built, for whoever waits for it to
    // land.
    pub(crate) fn pending(&self) -> Pending<T> {
        Pending::tracked(Arc::clone(&self.value), self.demand.clone())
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

// A resource a compiler thread or a later frame builds, which a caller waits
// for without blocking on it.
pub(crate) struct Pending<T> {
    pub(crate) value: Arc<OnceLock<T>>,
    pub(crate) demand: Option<DemandSlot>,
}

impl<T> Pending<T> {
    pub(crate) fn from_parts(value: Arc<OnceLock<T>>, demand: Option<DemandSlot>) -> Self {
        Self { value, demand }
    }

    pub(crate) fn tracked(value: Arc<OnceLock<T>>, demand: DemandSlot) -> Self {
        Self {
            value,
            demand: Some(demand),
        }
    }

    // Whether the resource is built.
    pub(crate) fn landed(&self) -> bool {
        self.value.get().is_some()
    }
}

impl<T: CompilerSend + CompilerSync + 'static> LazyGpuResource<T> {
    // Queues the creation on `lane` of the background compiler unless already
    // built or queued on that lane.
    pub(crate) fn queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        create: impl FnOnce() -> T + CompilerSend + 'static,
    ) {
        self.queue_lazy(compiler, lane, backend, || create);
    }

    // Like `queue`, building the job closure only when a queue slot is
    // actually acquired.
    pub(crate) fn queue_lazy<J>(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        make_create: impl FnOnce() -> J,
    ) where
        J: FnOnce() -> T + CompilerSend + 'static,
    {
        if self.value.get().is_some() {
            return;
        }
        match lane {
            CompileLane::Required | CompileLane::Demanded => {
                self.touch_demand(compiler);
                let Some(guard) = self.try_queue_demand() else {
                    if lane == CompileLane::Required {
                        compiler.promote_required(&self.demand);
                    }
                    return;
                };
                let create = make_create();
                let resource = self.clone();
                let run = move || {
                    resource.get_or_init(backend, create);
                };
                if lane == CompileLane::Required {
                    compiler.enqueue_required(guard, run);
                } else {
                    compiler.enqueue_demanded(guard, run);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            CompileLane::StandIn => {
                if let Some(guard) = self.try_queue_demand() {
                    self.enqueue_guarded(compiler, lane, backend, guard, make_create());
                }
            }
            CompileLane::WarmUp | CompileLane::Later => {
                if let Some(guard) = self.try_queue_warm_up() {
                    self.enqueue_guarded(compiler, lane, backend, guard, make_create());
                }
            }
        }
    }

    fn enqueue_guarded<G, F>(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        guard: G,
        create: F,
    ) where
        G: CompilerSend + 'static,
        F: FnOnce() -> T + CompilerSend + 'static,
    {
        let resource = self.clone();
        compiler.enqueue(lane, move || {
            let _guard = guard;
            resource.get_or_init(backend, create);
        });
    }
}

#[cfg(test)]
#[path = "tests/lazy_resource_tests.rs"]
mod tests;
