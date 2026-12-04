// Bounded per-lane job queues and live-demand tracking for `PipelineCompiler`.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use super::CompileLane;

#[cfg(not(target_arch = "wasm32"))]
pub(super) type Job = Box<dyn FnOnce() + Send + 'static>;
#[cfg(target_arch = "wasm32")]
pub(super) type Job = Box<dyn FnOnce()>;

pub(super) const MAX_QUEUED_DEMANDED: usize = 64;
pub(super) const MAX_QUEUED_WARM_UPS: usize = 64;

// Shared demand state for a pending pipeline: tracks the latest frame that
// requested it and whether a demanded job is currently queued or running.
#[derive(Default)]
struct DemandState {
    last_frame: AtomicU64,
    queued: AtomicBool,
}

#[derive(Clone, Default)]
pub(crate) struct DemandSlot(Arc<DemandState>);

impl DemandSlot {
    pub(crate) fn touch(&self, frame: u64) {
        self.0.last_frame.store(frame, Ordering::Relaxed);
    }

    pub(crate) fn last_frame(&self) -> u64 {
        self.0.last_frame.load(Ordering::Relaxed)
    }

    pub(crate) fn try_queue(&self) -> bool {
        !self.0.queued.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn is_queued(&self) -> bool {
        self.0.queued.load(Ordering::Acquire)
    }

    pub(crate) fn was_dropped(&self) -> bool {
        self.last_frame() > 0 && !self.is_queued()
    }

    fn clear_queued(&self) {
        self.0.queued.store(false, Ordering::Release);
    }
}

pub(super) struct QueuedDemand(pub(super) DemandSlot);

impl Drop for QueuedDemand {
    fn drop(&mut self) {
        self.0.clear_queued();
    }
}

pub(super) struct DemandedJob {
    job: Job,
    demand: Option<QueuedDemand>,
}

// The jobs waiting for a compiler thread, or on the web for an out-of-frame turn.
#[derive(Default)]
pub(super) struct Queues {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) stand_ins: VecDeque<Job>,
    // The stand-ins queued or building.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) stand_ins_pending: usize,
    pub(super) demanded: VecDeque<DemandedJob>,
    pub(super) warm_up: VecDeque<Job>,
    // Set by the last handle: the threads start nothing more.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerRole {
    // Only demanded pipelines (never warm-ups).
    DemandedOnly,
    // Warm-ups, plus demanded pipelines when `spread` is enabled.
    #[cfg(not(target_arch = "wasm32"))]
    WarmUp,
    // Sole background compiler thread: demanded first (regardless of `spread`),
    // then warm-ups.
    Single,
}

impl Queues {
    #[cfg(test)]
    pub(super) fn push(&mut self, lane: CompileLane, job: Job) {
        self.push_with_demand(lane, job, None, 0);
    }

    // Drops demanded jobs whose last request predates `active_frame`.
    pub(super) fn prune_stale(&mut self, active_frame: u64) -> usize {
        let before = self.demanded.len();
        self.demanded.retain(|entry| {
            entry
                .demand
                .as_ref()
                .is_none_or(|slot| slot.0.last_frame() >= active_frame)
        });
        before - self.demanded.len()
    }

    // Enqueues `job` into a bounded queue, pruning stale demanded entries or
    // evicting the oldest entry if full. Returns how many jobs were dropped.
    pub(super) fn push_with_demand(
        &mut self,
        lane: CompileLane,
        job: Job,
        demand: Option<QueuedDemand>,
        active_frame: u64,
    ) -> usize {
        match lane {
            #[cfg(not(target_arch = "wasm32"))]
            CompileLane::StandIn => {
                self.stand_ins.push_back(job);
                0
            }
            CompileLane::Demanded => {
                let mut dropped = 0;
                if self.demanded.len() >= MAX_QUEUED_DEMANDED {
                    dropped += self.prune_stale(active_frame);
                    if self.demanded.len() >= MAX_QUEUED_DEMANDED
                        && self.demanded.pop_front().is_some()
                    {
                        dropped += 1;
                    }
                }
                self.demanded.push_back(DemandedJob { job, demand });
                dropped
            }
            CompileLane::WarmUp | CompileLane::Later => {
                let mut dropped = 0;
                if self.warm_up.len() >= MAX_QUEUED_WARM_UPS && self.warm_up.pop_front().is_some() {
                    dropped += 1;
                }
                self.warm_up.push_back(job);
                dropped
            }
        }
    }

    // Drops stale demanded jobs, then picks the live demanded job requested on
    // the most recent frame (FIFO tie-break).
    fn pop_demanded(&mut self, active_frame: u64) -> (Option<Job>, usize) {
        let dropped = self.prune_stale(active_frame);
        let mut best_index = None;
        let mut best_frame = 0_u64;
        for (index, entry) in self.demanded.iter().enumerate() {
            let frame = entry
                .demand
                .as_ref()
                .map_or(u64::MAX, |slot| slot.0.last_frame());
            if best_index.is_none() || frame > best_frame {
                best_index = Some(index);
                best_frame = frame;
            }
        }
        let job = best_index
            .and_then(|index| self.demanded.remove(index))
            .map(|entry| match entry.demand {
                Some(guard) => {
                    let job = entry.job;
                    Box::new(move || {
                        let _guard = guard;
                        job();
                    }) as Job
                }
                None => entry.job,
            });
        (job, dropped)
    }

    // The next job a worker with `role` starts, whether it came from the
    // demanded lane, and how many stale demanded jobs were discarded.
    pub(super) fn next(
        &mut self,
        role: WorkerRole,
        active_frame: u64,
    ) -> (Option<(Job, bool)>, usize) {
        match role {
            WorkerRole::DemandedOnly => {
                let (job, dropped) = self.pop_demanded(active_frame);
                (job.map(|job| (job, true)), dropped)
            }
            #[cfg(not(target_arch = "wasm32"))]
            WorkerRole::WarmUp => (self.warm_up.pop_front().map(|job| (job, false)), 0),
            WorkerRole::Single => {
                let (demanded, dropped) = self.pop_demanded(active_frame);
                let next = demanded
                    .map(|job| (job, true))
                    .or_else(|| self.warm_up.pop_front().map(|job| (job, false)));
                (next, dropped)
            }
        }
    }
}
