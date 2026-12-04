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
// requested it and whether a demanded or warm-up job is currently queued or
// running.
#[derive(Default)]
struct DemandState {
    last_frame: AtomicU64,
    queued: AtomicBool,
    warmed: AtomicBool,
    ever_queued: AtomicBool,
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

    pub(crate) fn try_queue_demand(&self) -> Option<QueuedDemand> {
        if self.0.queued.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.0.ever_queued.store(true, Ordering::Release);
        Some(QueuedDemand(self.clone()))
    }

    pub(crate) fn try_queue_warm_up(&self) -> Option<QueuedWarmUp> {
        if self.0.warmed.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.0.ever_queued.store(true, Ordering::Release);
        Some(QueuedWarmUp(self.clone()))
    }

    pub(crate) fn is_queued(&self) -> bool {
        self.0.queued.load(Ordering::Acquire)
    }

    pub(crate) fn is_warmed(&self) -> bool {
        self.0.warmed.load(Ordering::Acquire)
    }

    pub(crate) fn was_dropped(&self) -> bool {
        self.0.ever_queued.load(Ordering::Acquire) && !self.is_queued() && !self.is_warmed()
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn clear_queued(&self) {
        self.0.queued.store(false, Ordering::Release);
    }

    fn clear_warmed(&self) {
        self.0.warmed.store(false, Ordering::Release);
    }
}

pub(crate) struct QueuedDemand(pub(super) DemandSlot);

impl Drop for QueuedDemand {
    fn drop(&mut self) {
        self.0.clear_queued();
    }
}

pub(crate) struct QueuedWarmUp(DemandSlot);

impl Drop for QueuedWarmUp {
    fn drop(&mut self) {
        self.0.clear_warmed();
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
    pub(super) required: VecDeque<DemandedJob>,
    pub(super) demanded: VecDeque<DemandedJob>,
    pub(super) warm_up: VecDeque<Job>,
    // Set by the last handle: the threads start nothing more.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkerRole {
    // Only required pipelines holding frame presentation.
    #[cfg(target_arch = "wasm32")]
    RequiredOnly,
    // Required and demanded pipelines (never warm-ups).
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

    // Moves a demanded entry matching `slot` into `required` when a pipeline
    // originally queued on `Demanded` is later required to unhold presentation.
    pub(super) fn promote_to_required(&mut self, slot: &DemandSlot, active_frame: u64) -> bool {
        let Some(index) = self
            .demanded
            .iter()
            .position(|entry| entry.demand.as_ref().is_some_and(|d| d.0.same(slot)))
        else {
            return false;
        };
        if let Some(entry) = self.demanded.remove(index) {
            push_bounded(&mut self.required, entry.job, entry.demand, active_frame);
            return true;
        }
        false
    }

    // Drops stale jobs whose last request predates `active_frame`.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn prune_stale(&mut self, active_frame: u64) -> usize {
        prune_lane(&mut self.required, active_frame) + prune_lane(&mut self.demanded, active_frame)
    }

    // Enqueues `job` into a bounded queue, pruning stale entries or evicting
    // the oldest entry if full. Returns how many jobs were dropped.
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
            CompileLane::Required => push_bounded(&mut self.required, job, demand, active_frame),
            CompileLane::Demanded => push_bounded(&mut self.demanded, job, demand, active_frame),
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

    // The next job a worker with `role` starts, whether it came from a
    // demanded/required lane, and how many stale jobs were discarded.
    pub(super) fn next(
        &mut self,
        role: WorkerRole,
        active_frame: u64,
    ) -> (Option<(Job, bool)>, usize) {
        match role {
            #[cfg(target_arch = "wasm32")]
            WorkerRole::RequiredOnly => {
                let (job, dropped) = pop_lane(&mut self.required, active_frame);
                (job.map(|job| (job, true)), dropped)
            }
            WorkerRole::DemandedOnly => {
                let (req, req_dropped) = pop_lane(&mut self.required, active_frame);
                if let Some(job) = req {
                    return (Some((job, true)), req_dropped);
                }
                let (job, dropped) = pop_lane(&mut self.demanded, active_frame);
                (job.map(|job| (job, true)), req_dropped + dropped)
            }
            #[cfg(not(target_arch = "wasm32"))]
            WorkerRole::WarmUp => (self.warm_up.pop_front().map(|job| (job, false)), 0),
            WorkerRole::Single => {
                let (req, req_dropped) = pop_lane(&mut self.required, active_frame);
                if let Some(job) = req {
                    return (Some((job, true)), req_dropped);
                }
                let (demanded, dropped) = pop_lane(&mut self.demanded, active_frame);
                let next = demanded
                    .map(|job| (job, true))
                    .or_else(|| self.warm_up.pop_front().map(|job| (job, false)));
                (next, req_dropped + dropped)
            }
        }
    }
}

fn prune_lane(queue: &mut VecDeque<DemandedJob>, active_frame: u64) -> usize {
    // `end_frame` advances `active_frame` when frame `F` finishes, so jobs
    // requested during frame `F` carry `last_frame == active_frame - 1` until
    // frame `F + 1` completes without re-demanding them.
    let min_frame = active_frame.saturating_sub(1);
    let before = queue.len();
    queue.retain(|entry| {
        entry
            .demand
            .as_ref()
            .is_none_or(|slot| slot.0.last_frame() >= min_frame)
    });
    before - queue.len()
}

fn push_bounded(
    queue: &mut VecDeque<DemandedJob>,
    job: Job,
    demand: Option<QueuedDemand>,
    active_frame: u64,
) -> usize {
    let mut dropped = 0;
    if queue.len() >= MAX_QUEUED_DEMANDED {
        dropped += prune_lane(queue, active_frame);
        if queue.len() >= MAX_QUEUED_DEMANDED && queue.pop_front().is_some() {
            dropped += 1;
        }
    }
    queue.push_back(DemandedJob { job, demand });
    dropped
}

fn pop_lane(queue: &mut VecDeque<DemandedJob>, active_frame: u64) -> (Option<Job>, usize) {
    let dropped = prune_lane(queue, active_frame);
    let mut best_index = None;
    let mut best_frame = 0_u64;
    for (index, entry) in queue.iter().enumerate() {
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
        .and_then(|index| queue.remove(index))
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
