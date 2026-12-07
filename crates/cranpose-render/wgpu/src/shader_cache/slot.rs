use crate::{
    lazy_resource::LazyGpuResource,
    pipeline_compiler::{CompileLane, PipelineCompiler, QueueState},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct PipelineKey {
    pub(super) source: u64,
    pub(super) overrides: u64,
    pub(super) forced: u64,
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) type PipelineIdentity = (u64, u64);

impl PipelineKey {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn identity(self) -> PipelineIdentity {
        (self.source, self.overrides)
    }

    pub(super) fn general(self) -> Self {
        Self {
            overrides: 0,
            ..self
        }
    }

    pub(super) fn is_general(self) -> bool {
        self == self.general()
    }
}

pub(super) struct PipelineSlot {
    pub(super) resource: LazyGpuResource<Option<wgpu::RenderPipeline>>,
    pub(super) queued_epoch: u64,
    pub(super) demanded_epoch: u64,
}

impl PipelineSlot {
    pub(super) fn new() -> Self {
        Self {
            resource: LazyGpuResource::new("runtime-shader"),
            queued_epoch: 0,
            demanded_epoch: 0,
        }
    }

    pub(super) fn is_ready(&self) -> bool {
        self.resource
            .get()
            .is_some_and(|built| built.as_ref().is_none_or(wgpu::RenderPipeline::await_ready))
    }

    pub(super) fn mark_queued(&mut self, epoch: u64, lane: CompileLane) {
        self.queued_epoch = epoch;
        if lane == CompileLane::Demanded {
            self.demanded_epoch = epoch;
        }
    }

    pub(super) fn next_epoch(
        compiler: &PipelineCompiler,
        existing: Option<&Self>,
        lane: CompileLane,
    ) -> Option<u64> {
        let (queued, demanded) = existing.map_or((0, 0), |s| (s.queued_epoch, s.demanded_epoch));
        match compiler.warm_queue_state(queued) {
            QueueState::BuildInline => None,
            QueueState::Enqueue(epoch) => Some(epoch),
            QueueState::InFlight if lane == CompileLane::Demanded && demanded != queued => {
                Some(queued)
            }
            QueueState::InFlight => None,
        }
    }
}
