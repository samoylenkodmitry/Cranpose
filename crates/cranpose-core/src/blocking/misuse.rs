use std::{collections::VecDeque, fmt::Write as _, panic::Location, time::Duration};

use web_time::Instant;

use super::native::QueuedJob;

const LONG_RUN_LIMIT: Duration = Duration::from_secs(1);
const QUEUE_WAIT_LIMIT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PoolLoad {
    SpareWorkers,
    AllWorkersBusy,
}

impl PoolLoad {
    pub(super) fn from_counts(busy: usize, limit: usize) -> Self {
        if busy >= limit {
            Self::AllWorkersBusy
        } else {
            Self::SpareWorkers
        }
    }
}

pub(super) struct QueuedMeta {
    pub(super) caller: &'static Location<'static>,
    pub(super) enqueued_at: Instant,
}

impl QueuedMeta {
    pub(super) fn now(caller: &'static Location<'static>) -> Self {
        Self {
            caller,
            enqueued_at: Instant::now(),
        }
    }
}

struct ActiveJob {
    id: u64,
    caller: &'static Location<'static>,
    started_at: Instant,
}

pub(super) struct LongRunWarning {
    caller: &'static Location<'static>,
    elapsed: Duration,
}

pub(super) struct QueueWaitWarning {
    waiter: &'static Location<'static>,
    waited: Duration,
    holders: Vec<(&'static Location<'static>, Duration)>,
}

#[derive(Default)]
pub(super) struct Warnings {
    long_run: Option<LongRunWarning>,
    queue_waits: Vec<QueueWaitWarning>,
}

impl Warnings {
    pub(super) fn emit(self) {
        if let Some(long_run) = self.long_run {
            log::warn!(
                "cranpose: blocking pool job at {} ran for {}ms (limit {}ms); long or waiting work belongs in its own BlockingExecutor or thread, and timers belong in delay or runAfter",
                long_run.caller,
                long_run.elapsed.as_millis(),
                LONG_RUN_LIMIT.as_millis(),
            );
        }
        for wait in self.queue_waits {
            emit_queue_wait(&wait);
        }
    }
}

pub(super) fn emit_queue_wait(wait: &QueueWaitWarning) {
    let mut holders = String::new();
    for (index, (location, elapsed)) in wait.holders.iter().enumerate() {
        if index > 0 {
            holders.push_str(", ");
        }
        if write!(holders, "{location} ({}ms)", elapsed.as_millis()).is_err() {
            break;
        }
    }
    if holders.is_empty() {
        holders.push_str("none");
    }
    log::warn!(
        "cranpose: blocking pool job at {} waited {}ms for a worker thread (limit {}ms); threads held by: {}; avoid sleeping or waiting on the shared pool — use delay, runAfter, or a dedicated BlockingExecutor",
        wait.waiter,
        wait.waited.as_millis(),
        QUEUE_WAIT_LIMIT.as_millis(),
        holders,
    );
}

#[derive(Default)]
pub(super) struct MisuseTracker {
    next_id: u64,
    active: Vec<ActiveJob>,
    last_finished: Option<(&'static Location<'static>, Duration)>,
    warned_long_run: Vec<&'static Location<'static>>,
    warned_queue_wait: Vec<&'static Location<'static>>,
}

impl MisuseTracker {
    fn snapshot_holders(&self, now: Instant) -> Vec<(&'static Location<'static>, Duration)> {
        if !self.active.is_empty() {
            return self
                .active
                .iter()
                .map(|job| (job.caller, now.saturating_duration_since(job.started_at)))
                .collect();
        }
        self.last_finished.into_iter().collect()
    }

    pub(super) fn check_waiting(
        &mut self,
        queue: &VecDeque<QueuedJob>,
        load: PoolLoad,
    ) -> Vec<QueueWaitWarning> {
        if load != PoolLoad::AllWorkersBusy {
            return Vec::new();
        }
        let Some(front) = queue.front() else {
            return Vec::new();
        };
        let now = Instant::now();
        if now.saturating_duration_since(front.meta.enqueued_at) < QUEUE_WAIT_LIMIT {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        let mut holders: Option<Vec<(&'static Location<'static>, Duration)>> = None;
        for job in queue {
            let waited = now.saturating_duration_since(job.meta.enqueued_at);
            if waited < QUEUE_WAIT_LIMIT {
                break;
            }
            if self.warned_queue_wait.contains(&job.meta.caller) {
                continue;
            }
            self.warned_queue_wait.push(job.meta.caller);
            let snapshot = holders
                .get_or_insert_with(|| self.snapshot_holders(now))
                .clone();
            warnings.push(QueueWaitWarning {
                waiter: job.meta.caller,
                waited,
                holders: snapshot,
            });
        }
        warnings
    }

    pub(super) fn start(
        &mut self,
        meta: &QueuedMeta,
        load: PoolLoad,
    ) -> (u64, Option<QueueWaitWarning>) {
        let now = Instant::now();
        let waited = now.saturating_duration_since(meta.enqueued_at);
        let warning = if load == PoolLoad::AllWorkersBusy
            && waited >= QUEUE_WAIT_LIMIT
            && !self.warned_queue_wait.contains(&meta.caller)
        {
            self.warned_queue_wait.push(meta.caller);
            Some(QueueWaitWarning {
                waiter: meta.caller,
                waited,
                holders: self.snapshot_holders(now),
            })
        } else {
            None
        };
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.active.push(ActiveJob {
            id,
            caller: meta.caller,
            started_at: now,
        });
        (id, warning)
    }

    pub(super) fn finish(
        &mut self,
        id: u64,
        queue: &VecDeque<QueuedJob>,
        load: PoolLoad,
    ) -> Warnings {
        let now = Instant::now();
        let queue_waits = self.check_waiting(queue, load);
        let long_run = self
            .active
            .iter()
            .position(|job| job.id == id)
            .and_then(|index| {
                let job = self.active.swap_remove(index);
                let elapsed = now.saturating_duration_since(job.started_at);
                self.last_finished = Some((job.caller, elapsed));
                if elapsed >= LONG_RUN_LIMIT && !self.warned_long_run.contains(&job.caller) {
                    self.warned_long_run.push(job.caller);
                    Some(LongRunWarning {
                        caller: job.caller,
                        elapsed,
                    })
                } else {
                    None
                }
            });
        Warnings {
            long_run,
            queue_waits,
        }
    }
}
