use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
    atomic::{AtomicBool, Ordering},
};

use super::{FinishInFlight, Job, Landing, Queues, WorkerRole, note_jobs_skipped};
use crate::pipeline_persist::DormantWatcher;

// How long the last handle waits for a lane to finish the pipeline it is
// building. Exiting while a thread is inside a driver compile can crash driver
// teardown (#859), so a dropped compiler lets active builds finish up to this
// cap instead of blocking indefinitely on a slow driver.
const LANE_FINISH_WAIT: web_time::Duration = web_time::Duration::from_secs(5);

// How long an idle burst warm-up thread (or a primary worker that never ran a
// demanded job, as on an empty launch) waits before exiting to release its
// stack and allocator caches. Once the primary worker has built a demanded
// pipeline it stays warm so later compiles after idle avoid spawning again.
const WORKER_IDLE_EXIT: web_time::Duration = web_time::Duration::from_secs(2);

#[cfg(feature = "test-support")]
static FAIL_WORKER_SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Forces background pipeline compiler thread creation to fail while held,
/// returning `WouldBlock` so integration tests can verify recovery through
/// public renderer entry points.
#[cfg(feature = "test-support")]
pub struct WorkerSpawnFailureGuard {
    _private: (),
}

#[cfg(feature = "test-support")]
impl WorkerSpawnFailureGuard {
    /// Installs an active spawn failure override until this guard is dropped.
    pub fn install() -> Self {
        FAIL_WORKER_SPAWNS.fetch_add(1, Ordering::AcqRel);
        Self { _private: () }
    }
}

#[cfg(feature = "test-support")]
impl Drop for WorkerSpawnFailureGuard {
    fn drop(&mut self) {
        FAIL_WORKER_SPAWNS.fetch_sub(1, Ordering::AcqRel);
    }
}

// Live compiler pools whose first worker can activate dormant persistence
// watchers off-frame. Lock order is always `ACTIVE_POOLS` before `Pool::queues`.
static ACTIVE_POOLS: Mutex<Vec<Weak<Pool>>> = Mutex::new(Vec::new());

fn register_active_pool(pool: &Arc<Pool>) {
    let weak = Arc::downgrade(pool);
    let mut pools = ACTIVE_POOLS.lock().unwrap_or_else(PoisonError::into_inner);
    pools.retain(|entry| entry.strong_count() > 0);
    if !pools.iter().any(|entry| Weak::ptr_eq(entry, &weak)) {
        pools.push(weak);
    }
}

// Wakes a live off-frame worker to activate dormant persistence watchers.
// Returns `false` when no compiler worker is currently running.
pub(crate) fn wake_worker_for_persist() -> bool {
    let target = {
        let mut pools = ACTIVE_POOLS.lock().unwrap_or_else(PoisonError::into_inner);
        let mut chosen = None;
        pools.retain(|entry| {
            let Some(pool) = entry.upgrade() else {
                return false;
            };
            if chosen.is_none() && pool.mark_persist_if_alive() {
                chosen = Some(pool);
            }
            true
        });
        chosen
    };
    if let Some(pool) = target {
        pool.queued.notify_all();
        true
    } else {
        false
    }
}

pub(crate) fn in_background_frame() -> bool {
    crate::thread_state::with(|state| state.background_frame.get())
}

#[derive(Clone, Copy, Default)]
pub(super) struct SpawnPlan {
    primary: bool,
    warm_ups: usize,
}

impl SpawnPlan {
    fn is_empty(self) -> bool {
        !self.primary && self.warm_ups == 0
    }
}

#[derive(Clone, Copy)]
pub(super) enum CallerWake {
    None,
    Notify,
    SpawnFirst,
    SpawnPlan(SpawnPlan),
}

enum NextStep {
    Service,
    Run(Job),
    Exit,
}

pub(super) struct Pool {
    queues: Mutex<Queues>,
    pub(super) queued: Condvar,
    done: Condvar,
    pub(super) spread: AtomicBool,
    available: AtomicBool,
    pub(super) max_warm_ups: usize,
    pub(super) landing: Arc<Landing>,
}

impl Pool {
    pub(super) fn new(max_warm_ups: usize) -> Self {
        Self {
            queues: Mutex::default(),
            queued: Condvar::new(),
            done: Condvar::new(),
            spread: AtomicBool::new(false),
            available: AtomicBool::new(true),
            max_warm_ups,
            landing: Arc::default(),
        }
    }

    #[inline]
    pub(super) fn is_available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn primary_role(&self) -> WorkerRole {
        if self.max_warm_ups == 0 {
            WorkerRole::Single
        } else {
            WorkerRole::DemandedOnly
        }
    }

    fn is_primary(role: WorkerRole) -> bool {
        matches!(role, WorkerRole::DemandedOnly | WorkerRole::Single)
    }

    pub(super) fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark_persist_if_alive(&self) -> bool {
        let mut queues = self.queues();
        if !queues.closed && (queues.primary_alive || queues.warm_up_alive > 0) {
            queues.persist_pending = true;
            true
        } else {
            false
        }
    }

    fn stand_in_landed(self: &Arc<Self>) {
        let wake = {
            let mut queues = self.queues();
            queues.stand_ins_pending = queues.stand_ins_pending.saturating_sub(1);
            let wake = if queues.stand_ins_pending == 0 && !queues.closed {
                queues.spawn_dirty = true;
                self.decide_wake(&mut queues, in_background_frame())
            } else {
                CallerWake::None
            };
            drop(queues);
            wake
        };
        self.wake(wake);
    }

    fn mark_worker_exited(&self, queues: &mut Queues, role: WorkerRole) {
        match role {
            WorkerRole::DemandedOnly | WorkerRole::Single => {
                queues.primary_alive = false;
                queues.primary_busy = false;
            }
            WorkerRole::WarmUp => {
                queues.warm_up_alive = queues.warm_up_alive.saturating_sub(1);
            }
        }
        if !queues.primary_alive && queues.warm_up_alive == 0 {
            self.done.notify_all();
        }
    }

    fn decide_wake(&self, queues: &mut Queues, in_frame: bool) -> CallerWake {
        if queues.closed {
            return CallerWake::None;
        }
        let any_alive = queues.primary_alive || queues.warm_up_alive > 0;
        if !any_alive {
            if !queues.has_any_job() {
                return CallerWake::None;
            }
            queues.primary_alive = true;
            queues.primary_busy = false;
            queues.primary_fallback = false;
            queues.spawn_dirty = true;
            return CallerWake::SpawnFirst;
        }
        // During a frame, never spawn on the render thread: a live worker wakes
        // and handles spawning further workers and persistence off-frame.
        if !in_frame && (!queues.primary_alive || queues.primary_busy) && queues.idle_warm_ups == 0
        {
            let plan = self.plan_workers(queues);
            if !plan.is_empty() {
                queues.spawn_dirty = false;
                return CallerWake::SpawnPlan(plan);
            }
        }
        CallerWake::Notify
    }

    // Waits for the next job or off-frame maintenance step. Marks the worker
    // exited under the same lock acquisition before returning `Exit` so callers
    // never observe a dying worker as alive.
    fn take(&self, role: WorkerRole) -> NextStep {
        let mut queues = self.queues();
        let mut waited_idle = false;
        let is_primary = Self::is_primary(role);
        loop {
            if is_primary {
                queues.primary_busy = false;
            }
            if queues.closed {
                self.mark_worker_exited(&mut queues, role);
                drop(queues);
                return NextStep::Exit;
            }
            if queues.spawn_dirty || queues.persist_pending {
                drop(queues);
                return NextStep::Service;
            }
            if let Some(job) = queues.stand_ins.pop_front() {
                if is_primary {
                    queues.primary_busy = true;
                    queues.ran_demanded = true;
                }
                drop(queues);
                return NextStep::Run(job);
            }
            if queues.stand_ins_pending == 0 {
                let demanded_before = queues.demanded.len();
                if let Some(job) = queues.next(role, self.spread.load(Ordering::Acquire)) {
                    if is_primary {
                        queues.primary_busy = true;
                        queues.ran_demanded |= queues.demanded.len() < demanded_before;
                    }
                    drop(queues);
                    return NextStep::Run(job);
                }
            }
            if role == WorkerRole::WarmUp {
                if waited_idle {
                    self.mark_worker_exited(&mut queues, role);
                    drop(queues);
                    return NextStep::Exit;
                }
                queues.idle_warm_ups += 1;
                let (next, timeout) = self
                    .queued
                    .wait_timeout(queues, WORKER_IDLE_EXIT)
                    .unwrap_or_else(PoisonError::into_inner);
                queues = next;
                waited_idle = timeout.timed_out();
                queues.idle_warm_ups -= 1;
            } else if !queues.ran_demanded {
                if waited_idle && queues.idle_warm_ups == queues.warm_up_alive {
                    self.mark_worker_exited(&mut queues, role);
                    drop(queues);
                    return NextStep::Exit;
                }
                let (next, timeout) = self
                    .queued
                    .wait_timeout(queues, WORKER_IDLE_EXIT)
                    .unwrap_or_else(PoisonError::into_inner);
                queues = next;
                waited_idle = timeout.timed_out();
            } else {
                waited_idle = false;
                queues = self
                    .queued
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    fn needed_workers(&self, queues: &Queues) -> SpawnPlan {
        if queues.closed {
            return SpawnPlan::default();
        }
        let spread = self.spread.load(Ordering::Acquire);
        let mut plan = SpawnPlan::default();
        let needs_primary = if self.max_warm_ups == 0 {
            queues.has_any_job()
        } else {
            !queues.stand_ins.is_empty() || !queues.demanded.is_empty()
        };
        if needs_primary && !queues.primary_alive {
            plan.primary = true;
        }
        if self.max_warm_ups > 0 && queues.warm_up_alive < self.max_warm_ups {
            let eligible = queues.stand_ins.len()
                + if queues.stand_ins_pending == 0 {
                    queues.warm_up.len() + if spread { queues.demanded.len() } else { 0 }
                } else {
                    0
                };
            plan.warm_ups = eligible
                .saturating_sub(queues.idle_warm_ups)
                .min(self.max_warm_ups - queues.warm_up_alive);
        }
        plan
    }

    // Reserves slots for the workers current queued demand needs without
    // calling `std::thread::Builder::spawn` under the queue mutex.
    fn plan_workers(&self, queues: &mut Queues) -> SpawnPlan {
        let plan = self.needed_workers(queues);
        if plan.primary {
            queues.primary_alive = true;
            queues.primary_busy = false;
            queues.primary_fallback = false;
        }
        if plan.warm_ups > 0 {
            queues.warm_up_alive += plan.warm_ups;
            queues.warm_up_fallback = false;
        }
        plan
    }

    fn service_off_frame(
        self: &Arc<Self>,
        role: WorkerRole,
        persist_scratch: &mut Vec<Weak<DormantWatcher>>,
    ) {
        let (plan, do_persist) = {
            let mut queues = self.queues();
            if Self::is_primary(role) {
                queues.primary_busy = false;
            }
            if queues.closed {
                return;
            }
            let check_spawn = std::mem::replace(&mut queues.spawn_dirty, false);
            let plan = if check_spawn {
                self.plan_workers(&mut queues)
            } else {
                SpawnPlan::default()
            };
            let do_persist = std::mem::replace(&mut queues.persist_pending, false)
                || crate::pipeline_persist::has_dirty_dormant();
            drop(queues);
            (plan, do_persist)
        };
        if !plan.is_empty() {
            self.spawn_planned(plan);
        }
        if do_persist {
            crate::pipeline_persist::activate_dormant_with_scratch(persist_scratch);
        }
    }

    fn spawn_planned(self: &Arc<Self>, plan: SpawnPlan) {
        let mut failed = SpawnPlan::default();
        if plan.primary
            && let Err(error) = spawn_worker_thread("cranpose-pipelines", self.primary_role(), self)
        {
            failed.primary = true;
            log::error!("[gpu-pipeline] background compiler failed to spawn: {error}");
        }
        for index in 0..plan.warm_ups {
            if let Err(error) = spawn_worker_thread("cranpose-warm-up", WorkerRole::WarmUp, self) {
                failed.warm_ups = plan.warm_ups - index;
                log::error!("[gpu-pipeline] warm-up compiler failed to spawn: {error}");
                break;
            }
        }
        if failed.is_empty() {
            self.queued.notify_all();
            return;
        }
        self.rollback_failed_spawns(failed);
    }

    fn rollback_failed_spawns(&self, failed: SpawnPlan) {
        let (wake_survivors, dropped_count, skipped) = {
            let mut queues = self.queues();
            if failed.primary {
                queues.primary_alive = false;
                queues.primary_busy = false;
            }
            if failed.warm_ups > 0 {
                queues.warm_up_alive = queues.warm_up_alive.saturating_sub(failed.warm_ups);
            }
            let outcome = if !queues.primary_alive && queues.warm_up_alive == 0 {
                self.available.store(false, Ordering::Release);
                let (count, skipped) = queues.clear_pending();
                self.done.notify_all();
                (false, count, Some(skipped))
            } else {
                if failed.primary && !queues.primary_alive {
                    queues.primary_fallback = true;
                }
                if failed.warm_ups > 0 && queues.warm_up_alive == 0 {
                    queues.warm_up_fallback = true;
                }
                (true, 0, None)
            };
            drop(queues);
            outcome
        };
        drop(skipped);
        if dropped_count > 0 {
            note_jobs_skipped(dropped_count);
            self.landing.abandon(dropped_count);
        }
        if wake_survivors {
            self.queued.notify_all();
        }
    }

    fn spawn_first_worker(self: &Arc<Self>) {
        match spawn_worker_thread("cranpose-pipelines", self.primary_role(), self) {
            Ok(()) => {
                self.available.store(true, Ordering::Release);
                self.queued.notify_all();
            }
            Err(error) => {
                log::error!("[gpu-pipeline] first background compiler failed to spawn: {error}");
                self.rollback_failed_spawns(SpawnPlan {
                    primary: true,
                    warm_ups: 0,
                });
            }
        }
    }

    pub(super) fn update(&self, update: impl FnOnce(&mut Queues)) -> CallerWake {
        let in_frame = in_background_frame();
        let mut queues = self.queues();
        update(&mut queues);
        if !queues.closed {
            queues.spawn_dirty = true;
        }
        let wake = self.decide_wake(&mut queues, in_frame);
        drop(queues);
        wake
    }

    pub(super) fn wake(self: &Arc<Self>, wake: CallerWake) {
        match wake {
            CallerWake::None => {}
            CallerWake::Notify => self.queued.notify_all(),
            CallerWake::SpawnFirst => self.spawn_first_worker(),
            CallerWake::SpawnPlan(plan) => self.spawn_planned(plan),
        }
    }

    pub(super) fn update_and_wake(self: &Arc<Self>, update: impl FnOnce(&mut Queues)) {
        let wake = self.update(update);
        self.wake(wake);
    }
}

struct WorkerExit {
    pool: Arc<Pool>,
    role: WorkerRole,
    exited_cleanly: bool,
}

impl Drop for WorkerExit {
    fn drop(&mut self) {
        if !self.exited_cleanly {
            let wake = {
                let mut queues = self.pool.queues();
                self.pool.mark_worker_exited(&mut queues, self.role);
                if !queues.closed {
                    queues.spawn_dirty = true;
                }
                let wake = self.pool.decide_wake(&mut queues, false);
                drop(queues);
                wake
            };
            self.pool.wake(wake);
        }
    }
}

// Counts a stand-in landed when its job ends or is dropped unstarted, so a
// compile that panics does not hold the other threads.
pub(super) struct StandInLanded(pub(super) Arc<Pool>);

impl Drop for StandInLanded {
    fn drop(&mut self) {
        self.0.stand_in_landed();
    }
}

pub(super) struct Workers {
    pub(super) pool: Arc<Pool>,
    // Jobs on `CompileLane::Later` held while drawing; behind a mutex only so
    // the handle stays `Sync`.
    pub(super) later: Mutex<Vec<Job>>,
}

impl Drop for Workers {
    fn drop(&mut self) {
        let (skipped_queued, skipped, skipped_later) = {
            let mut queues = self.pool.queues();
            queues.closed = true;
            let (count, pending) = queues.clear_pending();
            drop(queues);
            let later =
                std::mem::take(self.later.get_mut().unwrap_or_else(PoisonError::into_inner));
            (count, pending, later)
        };
        drop((skipped, skipped_later));
        note_jobs_skipped(skipped_queued);
        self.pool.queued.notify_all();
        let deadline = web_time::Instant::now() + LANE_FINISH_WAIT;
        let mut queues = self.pool.queues();
        while queues.primary_alive || queues.warm_up_alive > 0 {
            let left = deadline.saturating_duration_since(web_time::Instant::now());
            if left.is_zero() {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
            let (next, timeout) = self
                .pool
                .done
                .wait_timeout(queues, left)
                .unwrap_or_else(PoisonError::into_inner);
            queues = next;
            if timeout.timed_out() && (queues.primary_alive || queues.warm_up_alive > 0) {
                log::warn!(
                    "[gpu-pipeline] a compile outlived its renderer by {LANE_FINISH_WAIT:?}"
                );
                break;
            }
        }
    }
}

fn spawn_named_thread(name: &str, body: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    #[cfg(feature = "test-support")]
    if FAIL_WORKER_SPAWNS.load(Ordering::Acquire) > 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "injected worker spawn failure",
        ));
    }
    std::thread::Builder::new()
        .name(name.into())
        .spawn(body)
        .map(drop)
}

fn spawn_worker_thread(name: &str, role: WorkerRole, pool: &Arc<Pool>) -> std::io::Result<()> {
    let pool = Arc::clone(pool);
    spawn_named_thread(name, move || {
        let mut exit = WorkerExit {
            pool: Arc::clone(&pool),
            role,
            exited_cleanly: false,
        };
        crate::render::mark_thread_off_frame();
        register_active_pool(&pool);
        let mut persist_scratch = Vec::new();
        loop {
            pool.service_off_frame(role, &mut persist_scratch);
            match pool.take(role) {
                NextStep::Service => {}
                NextStep::Run(job) => {
                    let _in_flight = FinishInFlight;
                    crate::apple_pool::drain_after(job);
                    pool.landing.after_build();
                }
                NextStep::Exit => break,
            }
        }
        exit.exited_cleanly = true;
    })
}
