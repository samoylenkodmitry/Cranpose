#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
use std::{
    cell::Cell,
    sync::{Arc, OnceLock},
};

use web_time::Instant;

use crate::{
    pipeline_compiler::{CompileLane, CompilerSend, CompilerSync, PipelineCompiler, QueueState},
    pipeline_recorder::PipelineRecorder,
};

/// A GPU resource created once, by whichever thread asks first: a job
/// queued on the background compiler, or the frame that needs it. A frame
/// arriving while that job is under way waits for that one creation rather
/// than starting a second.
pub(crate) struct LazyGpuResource<T> {
    label: &'static str,
    value: Arc<OnceLock<T>>,
}

impl<T> Clone for LazyGpuResource<T> {
    fn clone(&self) -> Self {
        Self {
            label: self.label,
            value: Arc::clone(&self.value),
        }
    }
}

impl<T> LazyGpuResource<T> {
    pub(crate) fn new(label: &'static str) -> Self {
        Self {
            label,
            value: Arc::new(OnceLock::new()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_shared(label: &'static str, value: Arc<OnceLock<T>>) -> Self {
        Self { label, value }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn downgrade(&self) -> Weak<OnceLock<T>> {
        Arc::downgrade(&self.value)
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

    pub(crate) fn slot_addr(&self) -> usize {
        Arc::as_ptr(&self.value) as usize
    }

    // The resource while it is still being built at `queued_epoch`, for
    // whoever waits for it to land or cancel.
    pub(crate) fn pending_at(&self, queued_epoch: u64) -> Pending<T> {
        Pending::new(Arc::clone(&self.value), queued_epoch)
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

// Where one resource's build stands in the compiler's queue, so that a build
// queued ahead still moves forward once a frame asks for it.
#[derive(Default)]
pub(crate) struct QueuedBuild {
    // Compiler epoch in which the build was last queued (`0` = never queued).
    epoch: Cell<u64>,
    // Compiler epoch in which it was last queued on a demand or stand-in lane.
    demanded: Cell<u64>,
}

impl QueuedBuild {
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.get()
    }

    // Whether the build has yet to be queued on `lane`, or on one ahead of it.
    pub(crate) fn wants(&self, compiler: &PipelineCompiler, lane: CompileLane) -> bool {
        let queued = self.epoch.get();
        match compiler.warm_queue_state(queued) {
            QueueState::BuildInline => false,
            QueueState::Enqueue => true,
            QueueState::InFlight => demands_priority(lane) && self.demanded.get() != queued,
        }
    }

    pub(crate) fn queue<T: CompilerSend + CompilerSync + 'static>(
        &self,
        resource: &LazyGpuResource<T>,
        compiler: &PipelineCompiler,
        (lane, backend): (CompileLane, wgpu::Backend),
        create: impl FnOnce() -> T + CompilerSend + 'static,
    ) {
        let epoch = resource.queue(compiler, lane, backend, create);
        self.epoch.set(epoch);
        if demands_priority(lane) {
            self.demanded.set(epoch);
        }
    }
}

fn demands_priority(lane: CompileLane) -> bool {
    matches!(
        lane,
        CompileLane::StandIn | CompileLane::Demanded | CompileLane::Covered
    )
}

// A resource a compiler thread or a later frame builds, which a caller waits
// for without blocking on it.
pub(crate) struct Pending<T> {
    pub(crate) value: Arc<OnceLock<T>>,
    pub(crate) queued_epoch: u64,
}

impl<T> Clone for Pending<T> {
    fn clone(&self) -> Self {
        Self::new(Arc::clone(&self.value), self.queued_epoch)
    }
}

impl<T> Pending<T> {
    pub(crate) fn new(value: Arc<OnceLock<T>>, queued_epoch: u64) -> Self {
        Self {
            value,
            queued_epoch,
        }
    }

    // Whether the resource is built.
    pub(crate) fn landed(&self) -> bool {
        self.value.get().is_some()
    }
}

impl<T: CompilerSend + CompilerSync + 'static> LazyGpuResource<T> {
    // Queues the creation on `lane` of the background compiler and returns the
    // queue epoch assigned under the compiler's queue lock.
    pub(crate) fn queue(
        &self,
        compiler: &PipelineCompiler,
        lane: CompileLane,
        backend: wgpu::Backend,
        create: impl FnOnce() -> T + CompilerSend + 'static,
    ) -> u64 {
        let resource = self.clone();
        compiler.enqueue(lane, move || {
            resource.get_or_init(backend, create);
        })
    }
}

#[cfg(test)]
#[path = "tests/lazy_resource_tests.rs"]
mod tests;
